// Vulkan ASTC encoder working directly on captured dma-bufs.
use ash::{ext, khr, vk, Device, Entry, Instance};
use std::collections::HashMap;
use std::os::fd::{AsRawFd, IntoRawFd, OwnedFd};

pub struct Frame { pub id: u64, pub fd: OwnedFd, pub w: u32, pub h: u32, pub stride: u32, pub offset: u32, pub modifier: u64, pub pts: i64 }

struct Buf { b: vk::Buffer, m: vk::DeviceMemory, p: *mut u8, size: usize }
struct Img { img: vk::Image, mem: vk::DeviceMemory, view: vk::ImageView, ds: [vk::DescriptorSet; 2] }
struct Size { w: u32, h: u32, out: [Buf; 2], dirty: Buf }

/// Index 0 is 4x4 blocks (32 px tiles), index 1 is 6x6 blocks (48 px tiles).
pub const BS: [u32; 2] = [4, 6];
pub fn grid(w: u32, h: u32, k: usize) -> (u32, u32) { (w.div_ceil(BS[k] * 8), h.div_ceil(BS[k] * 8)) }

pub struct Enc {
    _entry: Entry, inst: Instance, pd: vk::PhysicalDevice, dev: Device, fdext: khr::external_memory_fd::Device,
    queue: vk::Queue, qf: u32, cb: vk::CommandBuffer, fence: vk::Fence, samp: vk::Sampler,
    dsl: [vk::DescriptorSetLayout; 2], layout: vk::PipelineLayout, pipe: [vk::Pipeline; 3], pool: vk::DescriptorPool,
    tab: Buf, size: Option<Size>, imgs: HashMap<u64, Img>,
}
unsafe impl Send for Enc {}

fn table() -> Vec<u32> {
    let mut t = vec![u32::MAX; 243];
    for v in 0..256u32 {
        let b = |h: u32, l: u32| (v >> l) & ((1 << (h - l + 1)) - 1);
        let (c, t3, t4) = if b(4, 2) == 7 { ((b(7, 5) << 2) | b(1, 0), 2, 2) }
            else if b(6, 5) == 3 { (b(4, 0), b(7, 7), 2) }
            else { (b(4, 0), b(6, 5), b(7, 7)) };
        let (t0, t1, t2) = if c & 3 == 3 { let c3 = (c >> 3) & 1; ((c3 << 1) | ((c >> 2) & 1 & !c3), (c >> 4) & 1, 2) }
            else if (c >> 2) & 3 == 3 { (c & 3, 2, 2) }
            else { let c1 = (c >> 1) & 1; ((c1 << 1) | (c & 1 & !c1), (c >> 2) & 3, (c >> 4) & 1) };
        let i = (t0 + 3 * t1 + 9 * t2 + 27 * t3 + 81 * t4) as usize;
        if t[i] == u32::MAX { t[i] = v; }
    }
    // Weight range 0..11 (trit + 2 bits), sorted by the value the decoder reconstructs
    let mut w: Vec<(u32, u32)> = (0..12).map(|i| {
        let (d, bits) = (i / 4, i % 4);
        let (a, b) = (if bits & 1 == 1 { 0x7f } else { 0 }, bits >> 1);
        let x = (d * 23 + ((b << 6) | (b << 2) | b)) ^ a;
        let mut u = (a & 0x20) | (x >> 2);
        if u > 32 { u += 1 }
        (u, d | bits << 2)
    }).collect();
    w.sort();
    t.extend(w.iter().map(|&(u, e)| e | u << 8));
    t
}

impl Enc {
    pub fn new() -> Enc { unsafe {
        let entry = Entry::linked();
        let app = vk::ApplicationInfo::default().api_version(vk::API_VERSION_1_3);
        let inst = entry.create_instance(&vk::InstanceCreateInfo::default().application_info(&app), None).unwrap();
        let pd = inst.enumerate_physical_devices().unwrap().into_iter()
            .find(|&p| inst.get_physical_device_properties(p).device_type != vk::PhysicalDeviceType::CPU).expect("no GPU");
        // Async compute queue, so encoding does not wait behind the compositor's drawing
        let qf = inst.get_physical_device_queue_family_properties(pd).iter().position(|q|
            q.queue_flags.contains(vk::QueueFlags::COMPUTE) && !q.queue_flags.contains(vk::QueueFlags::GRAPHICS)).unwrap_or(0) as u32;
        let prio = [1.0];
        let qi = [vk::DeviceQueueCreateInfo::default().queue_family_index(qf).queue_priorities(&prio)];
        let exts = [khr::external_memory_fd::NAME.as_ptr(), ext::external_memory_dma_buf::NAME.as_ptr(),
            ext::image_drm_format_modifier::NAME.as_ptr(), ext::queue_family_foreign::NAME.as_ptr()];
        let dev = inst.create_device(pd, &vk::DeviceCreateInfo::default().queue_create_infos(&qi).enabled_extension_names(&exts), None).unwrap();
        let fdext = khr::external_memory_fd::Device::new(&inst, &dev);
        let queue = dev.get_device_queue(qf, 0);
        let bind = |n, t| vk::DescriptorSetLayoutBinding::default().binding(n).descriptor_type(t)
            .descriptor_count(1).stage_flags(vk::ShaderStageFlags::COMPUTE);
        let sb = vk::DescriptorType::STORAGE_BUFFER;
        let binds = [bind(0, vk::DescriptorType::COMBINED_IMAGE_SAMPLER), bind(1, sb), bind(2, sb), bind(3, sb)];
        let l = dev.create_descriptor_set_layout(&vk::DescriptorSetLayoutCreateInfo::default().bindings(&binds), None).unwrap();
        let dsl = [l, l];
        let pcr = [vk::PushConstantRange::default().stage_flags(vk::ShaderStageFlags::COMPUTE).size(16)];
        let layout = dev.create_pipeline_layout(&vk::PipelineLayoutCreateInfo::default().set_layouts(&dsl[..1]).push_constant_ranges(&pcr), None).unwrap();
        let spv = ash::util::read_spv(&mut std::io::Cursor::new(&include_bytes!(concat!(env!("OUT_DIR"), "/astc.spv"))[..])).unwrap();
        let sm = dev.create_shader_module(&vk::ShaderModuleCreateInfo::default().code(&spv), None).unwrap();
        let pipe = [(4, 0), (6, 0), (6, 1)].map(|(bs, linear)| {
            let sme = [0, 1].map(|i| vk::SpecializationMapEntry { constant_id: i, offset: i * 4, size: 4 });
            let sd: Vec<u8> = [bs, linear].iter().flat_map(|x: &i32| x.to_ne_bytes()).collect();
            let spec = vk::SpecializationInfo::default().map_entries(&sme).data(&sd);
            let stage = vk::PipelineShaderStageCreateInfo::default().stage(vk::ShaderStageFlags::COMPUTE).module(sm).name(c"main").specialization_info(&spec);
            dev.create_compute_pipelines(vk::PipelineCache::null(), &[vk::ComputePipelineCreateInfo::default().stage(stage).layout(layout)], None).unwrap()[0]
        });
        let ps = [vk::DescriptorPoolSize { ty: vk::DescriptorType::COMBINED_IMAGE_SAMPLER, descriptor_count: 128 },
                  vk::DescriptorPoolSize { ty: sb, descriptor_count: 384 }];
        let pool = dev.create_descriptor_pool(&vk::DescriptorPoolCreateInfo::default().max_sets(128).pool_sizes(&ps)
            .flags(vk::DescriptorPoolCreateFlags::FREE_DESCRIPTOR_SET), None).unwrap();
        let cp = dev.create_command_pool(&vk::CommandPoolCreateInfo::default().queue_family_index(qf)
            .flags(vk::CommandPoolCreateFlags::RESET_COMMAND_BUFFER), None).unwrap();
        let cb = dev.allocate_command_buffers(&vk::CommandBufferAllocateInfo::default().command_pool(cp).command_buffer_count(1)).unwrap()[0];
        let fence = dev.create_fence(&vk::FenceCreateInfo::default(), None).unwrap();
        let samp = dev.create_sampler(&vk::SamplerCreateInfo::default(), None).unwrap();
        let tb = table();
        let tab = buffer(&inst, pd, &dev, tb.len() * 4);
        std::ptr::copy_nonoverlapping(tb.as_ptr() as *const u8, tab.p, tb.len() * 4);
        Enc { _entry: entry, inst, pd, dev, fdext, queue, qf, cb, fence, samp, dsl, layout, pipe, pool, tab, size: None, imgs: HashMap::new() }
    } }

    /// Drops all per-size state when the monitor size changed. Every tile then counts as dirty.
    pub fn ensure_size(&mut self, w: u32, h: u32) -> bool {
        if self.size.as_ref().is_some_and(|s| s.w == w && s.h == h) { return false }
        for id in self.imgs.keys().copied().collect::<Vec<_>>() { self.forget(id); }
        if let Some(s) = self.size.take() { for b in s.out.into_iter().chain([s.dirty]) { unsafe { self.dev.destroy_buffer(b.b, None); self.dev.free_memory(b.m, None); } } }
        let mk = |n| buffer(&self.inst, self.pd, &self.dev, n);
        let n = |k| { let (x, y) = grid(w, h, k); (x * y) as usize };
        self.size = Some(Size { w, h, out: [mk(n(0) * 1024), mk(n(1) * 1024)], dirty: mk(n(0) * 4) });
        true
    }

    pub fn forget(&mut self, id: u64) {
        if let Some(i) = self.imgs.remove(&id) { unsafe {
            self.dev.free_descriptor_sets(self.pool, &i.ds).unwrap();
            self.dev.destroy_image_view(i.view, None); self.dev.destroy_image(i.img, None); self.dev.free_memory(i.mem, None);
        } }
    }

    unsafe fn import(&self, f: &Frame) -> Img {
        let ht = vk::ExternalMemoryHandleTypeFlags::DMA_BUF_EXT;
        let planes = [vk::SubresourceLayout { offset: f.offset as u64, row_pitch: f.stride as u64, ..Default::default() }];
        let mut mi = vk::ImageDrmFormatModifierExplicitCreateInfoEXT::default().drm_format_modifier(f.modifier).plane_layouts(&planes);
        let mut ei = vk::ExternalMemoryImageCreateInfo::default().handle_types(ht);
        let img = self.dev.create_image(&vk::ImageCreateInfo::default().image_type(vk::ImageType::TYPE_2D).format(vk::Format::B8G8R8A8_UNORM)
            .extent(vk::Extent3D { width: f.w, height: f.h, depth: 1 }).mip_levels(1).array_layers(1).samples(vk::SampleCountFlags::TYPE_1)
            .tiling(vk::ImageTiling::DRM_FORMAT_MODIFIER_EXT).usage(vk::ImageUsageFlags::SAMPLED).push_next(&mut mi).push_next(&mut ei), None).unwrap();
        let req = self.dev.get_image_memory_requirements(img);
        let mut fp = vk::MemoryFdPropertiesKHR::default();
        self.fdext.get_memory_fd_properties(ht, f.fd.as_raw_fd(), &mut fp).unwrap();
        let mut ii = vk::ImportMemoryFdInfoKHR::default().handle_type(ht).fd(f.fd.try_clone().unwrap().into_raw_fd());
        let mut di = vk::MemoryDedicatedAllocateInfo::default().image(img);
        let mem = self.dev.allocate_memory(&vk::MemoryAllocateInfo::default().allocation_size(req.size)
            .memory_type_index((req.memory_type_bits & fp.memory_type_bits).trailing_zeros()).push_next(&mut ii).push_next(&mut di), None).unwrap();
        self.dev.bind_image_memory(img, mem, 0).unwrap();
        let view = self.dev.create_image_view(&vk::ImageViewCreateInfo::default().image(img).view_type(vk::ImageViewType::TYPE_2D)
            .format(vk::Format::B8G8R8A8_UNORM).subresource_range(RANGE), None).unwrap();
        let ds = self.dev.allocate_descriptor_sets(&vk::DescriptorSetAllocateInfo::default().descriptor_pool(self.pool).set_layouts(&self.dsl)).unwrap();
        let s = self.size.as_ref().unwrap();
        for k in 0..2 {
            let im = [vk::DescriptorImageInfo { sampler: self.samp, image_view: view, image_layout: vk::ImageLayout::GENERAL }];
            let bi = |b: &Buf| [vk::DescriptorBufferInfo { buffer: b.b, offset: 0, range: vk::WHOLE_SIZE }];
            let (a, b, c) = (bi(&s.out[k]), bi(&self.tab), bi(&s.dirty));
            let wr = |n, t| vk::WriteDescriptorSet::default().dst_set(ds[k]).dst_binding(n).descriptor_type(t);
            let sb = vk::DescriptorType::STORAGE_BUFFER;
            self.dev.update_descriptor_sets(&[wr(0, vk::DescriptorType::COMBINED_IMAGE_SAMPLER).image_info(&im),
                wr(1, sb).buffer_info(&a), wr(2, sb).buffer_info(&b), wr(3, sb).buffer_info(&c)], &[]);
        }
        Img { img, mem, view, ds: [ds[0], ds[1]] }
    }

    pub fn encode(&mut self, f: &Frame, k: usize) { self.run(f, k, k) }
    /// The whole picture in 6x6 blocks, row by row, ready to send as it is.
    pub fn encode_whole(&mut self, f: &Frame) { self.run(f, 1, 2) }
    pub fn whole(&self) -> &[u8] { self.tiles(1).as_flattened() }

    fn run(&mut self, f: &Frame, k: usize, pipe: usize) { unsafe {
        if !self.imgs.contains_key(&f.id) { let i = self.import(f); self.imgs.insert(f.id, i); }
        let (i, d) = (&self.imgs[&f.id], &self.dev);
        // Wait for the compositor's rendering to finish (implicit sync on the dma-buf)
        let mut p = libc::pollfd { fd: f.fd.as_raw_fd(), events: libc::POLLIN, revents: 0 };
        libc::poll(&mut p, 1, 50);
        let (gx, gy) = grid(f.w, f.h, k);
        d.begin_command_buffer(self.cb, &vk::CommandBufferBeginInfo::default().flags(vk::CommandBufferUsageFlags::ONE_TIME_SUBMIT)).unwrap();
        let b = vk::ImageMemoryBarrier::default().image(i.img).subresource_range(RANGE).old_layout(vk::ImageLayout::GENERAL).new_layout(vk::ImageLayout::GENERAL)
            .src_queue_family_index(vk::QUEUE_FAMILY_FOREIGN_EXT).dst_queue_family_index(self.qf).dst_access_mask(vk::AccessFlags::SHADER_READ);
        d.cmd_pipeline_barrier(self.cb, vk::PipelineStageFlags::TOP_OF_PIPE, vk::PipelineStageFlags::COMPUTE_SHADER, Default::default(), &[], &[], &[b]);
        d.cmd_bind_pipeline(self.cb, vk::PipelineBindPoint::COMPUTE, self.pipe[pipe]);
        d.cmd_bind_descriptor_sets(self.cb, vk::PipelineBindPoint::COMPUTE, self.layout, 0, &i.ds[k..k + 1], &[]);
        let pc: Vec<u8> = [f.w, f.h, gx, gy].iter().flat_map(|x| x.to_ne_bytes()).collect();
        d.cmd_push_constants(self.cb, self.layout, vk::ShaderStageFlags::COMPUTE, 0, &pc);
        d.cmd_dispatch(self.cb, gx, gy, 1);
        d.cmd_pipeline_barrier(self.cb, vk::PipelineStageFlags::COMPUTE_SHADER, vk::PipelineStageFlags::HOST, Default::default(),
            &[vk::MemoryBarrier::default().src_access_mask(vk::AccessFlags::SHADER_WRITE).dst_access_mask(vk::AccessFlags::HOST_READ)], &[], &[]);
        d.end_command_buffer(self.cb).unwrap();
        let cs = [self.cb];
        d.queue_submit(self.queue, &[vk::SubmitInfo::default().command_buffers(&cs)], self.fence).unwrap();
        d.wait_for_fences(&[self.fence], true, u64::MAX).unwrap();
        d.reset_fences(&[self.fence]).unwrap();
    } }

    /// Moves the shader's dirty flags into `set`, returning how many tiles changed.
    pub fn take_dirty(&mut self, set: &mut [bool]) -> usize {
        let s = self.size.as_ref().unwrap();
        let d = unsafe { std::slice::from_raw_parts_mut(s.dirty.p as *mut u32, s.dirty.size / 4) };
        let mut n = 0;
        for (a, b) in set.iter_mut().zip(d) { *a = *b != 0; if *a { n += 1; *b = 0; } }
        n
    }
    pub fn tiles(&self, k: usize) -> &[[u8; 1024]] {
        let b = &self.size.as_ref().unwrap().out[k];
        unsafe { std::slice::from_raw_parts(b.p as *const [u8; 1024], b.size / 1024) }
    }
}

const RANGE: vk::ImageSubresourceRange = vk::ImageSubresourceRange { aspect_mask: vk::ImageAspectFlags::COLOR, base_mip_level: 0, level_count: 1, base_array_layer: 0, layer_count: 1 };

fn buffer(inst: &Instance, pd: vk::PhysicalDevice, dev: &Device, size: usize) -> Buf { unsafe {
    let mp = inst.get_physical_device_memory_properties(pd);
    let b = dev.create_buffer(&vk::BufferCreateInfo::default().size(size as u64).usage(vk::BufferUsageFlags::STORAGE_BUFFER), None).unwrap();
    let r = dev.get_buffer_memory_requirements(b);
    let want = vk::MemoryPropertyFlags::HOST_VISIBLE | vk::MemoryPropertyFlags::HOST_COHERENT | vk::MemoryPropertyFlags::HOST_CACHED;
    let i = (0..mp.memory_type_count).find(|&i| r.memory_type_bits & (1 << i) != 0 && mp.memory_types[i as usize].property_flags.contains(want)).unwrap();
    let m = dev.allocate_memory(&vk::MemoryAllocateInfo::default().allocation_size(r.size).memory_type_index(i), None).unwrap();
    dev.bind_buffer_memory(b, m, 0).unwrap();
    let p = dev.map_memory(m, 0, vk::WHOLE_SIZE, vk::MemoryMapFlags::empty()).unwrap() as *mut u8;
    std::ptr::write_bytes(p, 0, size);
    Buf { b, m, p, size }
} }
