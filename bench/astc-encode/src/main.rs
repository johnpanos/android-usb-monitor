// Usage: astc-encode <in.rgba> <w> <h> <4|6> <out.astc>
use ash::{vk, Entry};
use std::time::{Duration, Instant};

fn trit_table() -> Vec<u32> {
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
    assert!(t.iter().all(|&x| x != u32::MAX));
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

fn stats(name: &str, v: &mut Vec<f64>) {
    v.sort_by(|a, b| a.total_cmp(b));
    println!("  {name:<26} median {:.3} ms   p99 {:.3} ms", v[v.len() / 2], v[v.len() * 99 / 100]);
}

fn main() {
    let a: Vec<String> = std::env::args().collect();
    let (w, h, bs): (u32, u32, u32) = (a[2].parse().unwrap(), a[3].parse().unwrap(), a[4].parse().unwrap());
    let rgba = std::fs::read(&a[1]).unwrap();
    assert_eq!(rgba.len(), (w * h * 4) as usize);
    let (bw, bh) = (w.div_ceil(bs), h.div_ceil(bs));
    let out_size = (bw * bh * 16) as u64;
    unsafe {
        let entry = Entry::linked();
        let app = vk::ApplicationInfo::default().api_version(vk::API_VERSION_1_3);
        let inst = entry.create_instance(&vk::InstanceCreateInfo::default().application_info(&app), None).unwrap();
        let pd = inst.enumerate_physical_devices().unwrap().into_iter()
            .find(|&p| inst.get_physical_device_properties(p).device_type != vk::PhysicalDeviceType::CPU).unwrap();
        let period = inst.get_physical_device_properties(pd).limits.timestamp_period as f64;
        // Dedicated async compute queue, so encoding does not queue behind the compositor
        let qf = inst.get_physical_device_queue_family_properties(pd).iter().position(|q|
            q.queue_flags.contains(vk::QueueFlags::COMPUTE) && !q.queue_flags.contains(vk::QueueFlags::GRAPHICS)).unwrap() as u32;
        let prio = [1.0];
        let qi = [vk::DeviceQueueCreateInfo::default().queue_family_index(qf).queue_priorities(&prio)];
        let dev = inst.create_device(pd, &vk::DeviceCreateInfo::default().queue_create_infos(&qi), None).unwrap();
        let queue = dev.get_device_queue(qf, 0);
        let mp = inst.get_physical_device_memory_properties(pd);
        let alloc = |r: vk::MemoryRequirements, f: vk::MemoryPropertyFlags| {
            let i = (0..mp.memory_type_count).find(|&i| r.memory_type_bits & (1 << i) != 0
                && mp.memory_types[i as usize].property_flags.contains(f)).unwrap();
            dev.allocate_memory(&vk::MemoryAllocateInfo::default().allocation_size(r.size).memory_type_index(i), None).unwrap()
        };
        let buffer = |size: u64, usage| {
            let b = dev.create_buffer(&vk::BufferCreateInfo::default().size(size).usage(usage), None).unwrap();
            let m = alloc(dev.get_buffer_memory_requirements(b), vk::MemoryPropertyFlags::HOST_VISIBLE
                | vk::MemoryPropertyFlags::HOST_COHERENT | vk::MemoryPropertyFlags::HOST_CACHED);
            dev.bind_buffer_memory(b, m, 0).unwrap();
            (b, dev.map_memory(m, 0, size, vk::MemoryMapFlags::empty()).unwrap() as *mut u8)
        };
        let (up, up_p) = buffer(rgba.len() as u64, vk::BufferUsageFlags::TRANSFER_SRC);
        std::ptr::copy_nonoverlapping(rgba.as_ptr(), up_p, rgba.len());
        let (out, out_p) = buffer(out_size, vk::BufferUsageFlags::STORAGE_BUFFER);
        let table = trit_table();
        let (tab, tab_p) = buffer(table.len() as u64 * 4, vk::BufferUsageFlags::STORAGE_BUFFER);
        std::ptr::copy_nonoverlapping(table.as_ptr() as *const u8, tab_p, table.len() * 4);

        let img = dev.create_image(&vk::ImageCreateInfo::default().image_type(vk::ImageType::TYPE_2D)
            .format(vk::Format::R8G8B8A8_UNORM).extent(vk::Extent3D { width: w, height: h, depth: 1 })
            .mip_levels(1).array_layers(1).samples(vk::SampleCountFlags::TYPE_1)
            .usage(vk::ImageUsageFlags::SAMPLED | vk::ImageUsageFlags::TRANSFER_DST), None).unwrap();
        let m = alloc(dev.get_image_memory_requirements(img), vk::MemoryPropertyFlags::DEVICE_LOCAL);
        dev.bind_image_memory(img, m, 0).unwrap();
        let range = vk::ImageSubresourceRange::default().aspect_mask(vk::ImageAspectFlags::COLOR).level_count(1).layer_count(1);
        let view = dev.create_image_view(&vk::ImageViewCreateInfo::default().image(img)
            .view_type(vk::ImageViewType::TYPE_2D).format(vk::Format::R8G8B8A8_UNORM).subresource_range(range), None).unwrap();
        let samp = dev.create_sampler(&vk::SamplerCreateInfo::default(), None).unwrap();

        let bind = |n, t| vk::DescriptorSetLayoutBinding::default().binding(n).descriptor_type(t)
            .descriptor_count(1).stage_flags(vk::ShaderStageFlags::COMPUTE);
        let binds = [bind(0, vk::DescriptorType::COMBINED_IMAGE_SAMPLER), bind(1, vk::DescriptorType::STORAGE_BUFFER), bind(2, vk::DescriptorType::STORAGE_BUFFER)];
        let dsl = [dev.create_descriptor_set_layout(&vk::DescriptorSetLayoutCreateInfo::default().bindings(&binds), None).unwrap()];
        let pcr = [vk::PushConstantRange::default().stage_flags(vk::ShaderStageFlags::COMPUTE).size(16)];
        let layout = dev.create_pipeline_layout(&vk::PipelineLayoutCreateInfo::default().set_layouts(&dsl).push_constant_ranges(&pcr), None).unwrap();
        let spv = ash::util::read_spv(&mut std::io::Cursor::new(&include_bytes!(concat!(env!("CARGO_MANIFEST_DIR"), "/shaders/astc.spv"))[..])).unwrap();
        let sm = dev.create_shader_module(&vk::ShaderModuleCreateInfo::default().code(&spv), None).unwrap();
        let sme = [vk::SpecializationMapEntry { constant_id: 0, offset: 0, size: 4 }];
        let sd = (bs as i32).to_ne_bytes();
        let spec = vk::SpecializationInfo::default().map_entries(&sme).data(&sd);
        let stage = vk::PipelineShaderStageCreateInfo::default().stage(vk::ShaderStageFlags::COMPUTE).module(sm).name(c"main").specialization_info(&spec);
        let pipe = dev.create_compute_pipelines(vk::PipelineCache::null(), &[vk::ComputePipelineCreateInfo::default().stage(stage).layout(layout)], None).unwrap()[0];
        let ps = [vk::DescriptorPoolSize { ty: vk::DescriptorType::COMBINED_IMAGE_SAMPLER, descriptor_count: 1 },
                  vk::DescriptorPoolSize { ty: vk::DescriptorType::STORAGE_BUFFER, descriptor_count: 2 }];
        let dp = dev.create_descriptor_pool(&vk::DescriptorPoolCreateInfo::default().max_sets(1).pool_sizes(&ps), None).unwrap();
        let ds = dev.allocate_descriptor_sets(&vk::DescriptorSetAllocateInfo::default().descriptor_pool(dp).set_layouts(&dsl)).unwrap();
        let ii = [vk::DescriptorImageInfo { sampler: samp, image_view: view, image_layout: vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL }];
        let bi = |b| [vk::DescriptorBufferInfo { buffer: b, offset: 0, range: vk::WHOLE_SIZE }];
        let (b1, b2) = (bi(out), bi(tab));
        let wr = |n, t| vk::WriteDescriptorSet::default().dst_set(ds[0]).dst_binding(n).descriptor_type(t);
        dev.update_descriptor_sets(&[wr(0, vk::DescriptorType::COMBINED_IMAGE_SAMPLER).image_info(&ii),
            wr(1, vk::DescriptorType::STORAGE_BUFFER).buffer_info(&b1), wr(2, vk::DescriptorType::STORAGE_BUFFER).buffer_info(&b2)], &[]);

        let qp = dev.create_query_pool(&vk::QueryPoolCreateInfo::default().query_type(vk::QueryType::TIMESTAMP).query_count(2), None).unwrap();
        let cp = dev.create_command_pool(&vk::CommandPoolCreateInfo::default().queue_family_index(qf), None).unwrap();
        let cb = dev.allocate_command_buffers(&vk::CommandBufferAllocateInfo::default().command_pool(cp).command_buffer_count(2)).unwrap();
        let fence = dev.create_fence(&vk::FenceCreateInfo::default(), None).unwrap();
        let submit = |c: vk::CommandBuffer| {
            let cs = [c];
            dev.queue_submit(queue, &[vk::SubmitInfo::default().command_buffers(&cs)], fence).unwrap();
            dev.wait_for_fences(&[fence], true, u64::MAX).unwrap();
            dev.reset_fences(&[fence]).unwrap();
        };
        // One-off image upload
        dev.begin_command_buffer(cb[0], &vk::CommandBufferBeginInfo::default()).unwrap();
        let ib = |o, n, sa, da| vk::ImageMemoryBarrier::default().image(img).subresource_range(range).old_layout(o).new_layout(n)
            .src_access_mask(sa).dst_access_mask(da).src_queue_family_index(vk::QUEUE_FAMILY_IGNORED).dst_queue_family_index(vk::QUEUE_FAMILY_IGNORED);
        dev.cmd_pipeline_barrier(cb[0], vk::PipelineStageFlags::TOP_OF_PIPE, vk::PipelineStageFlags::TRANSFER, Default::default(), &[], &[],
            &[ib(vk::ImageLayout::UNDEFINED, vk::ImageLayout::TRANSFER_DST_OPTIMAL, vk::AccessFlags::empty(), vk::AccessFlags::TRANSFER_WRITE)]);
        dev.cmd_copy_buffer_to_image(cb[0], up, img, vk::ImageLayout::TRANSFER_DST_OPTIMAL, &[vk::BufferImageCopy::default()
            .image_subresource(vk::ImageSubresourceLayers::default().aspect_mask(vk::ImageAspectFlags::COLOR).layer_count(1))
            .image_extent(vk::Extent3D { width: w, height: h, depth: 1 })]);
        dev.cmd_pipeline_barrier(cb[0], vk::PipelineStageFlags::TRANSFER, vk::PipelineStageFlags::COMPUTE_SHADER, Default::default(), &[], &[],
            &[ib(vk::ImageLayout::TRANSFER_DST_OPTIMAL, vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL, vk::AccessFlags::TRANSFER_WRITE, vk::AccessFlags::SHADER_READ)]);
        dev.end_command_buffer(cb[0]).unwrap();
        submit(cb[0]);
        // Per-frame encode
        dev.begin_command_buffer(cb[1], &vk::CommandBufferBeginInfo::default()).unwrap();
        dev.cmd_reset_query_pool(cb[1], qp, 0, 2);
        dev.cmd_write_timestamp(cb[1], vk::PipelineStageFlags::TOP_OF_PIPE, qp, 0);
        dev.cmd_bind_pipeline(cb[1], vk::PipelineBindPoint::COMPUTE, pipe);
        dev.cmd_bind_descriptor_sets(cb[1], vk::PipelineBindPoint::COMPUTE, layout, 0, &ds, &[]);
        let pc: Vec<u8> = [w, h, bw, bh].iter().flat_map(|x| x.to_ne_bytes()).collect();
        dev.cmd_push_constants(cb[1], layout, vk::ShaderStageFlags::COMPUTE, 0, &pc);
        dev.cmd_dispatch(cb[1], bw.div_ceil(8), bh.div_ceil(8), 1);
        dev.cmd_pipeline_barrier(cb[1], vk::PipelineStageFlags::COMPUTE_SHADER, vk::PipelineStageFlags::HOST, Default::default(),
            &[vk::MemoryBarrier::default().src_access_mask(vk::AccessFlags::SHADER_WRITE).dst_access_mask(vk::AccessFlags::HOST_READ)], &[], &[]);
        dev.cmd_write_timestamp(cb[1], vk::PipelineStageFlags::BOTTOM_OF_PIPE, qp, 1);
        dev.end_command_buffer(cb[1]).unwrap();

        println!("{bs}x{bs}: {:.2} MB/frame, {:.2} Gbps at 120 Hz full-screen", out_size as f64 / 1e6, out_size as f64 * 8.0 * 120.0 / 1e9);
        for (label, pace) in [("back-to-back", false), ("paced at 120 Hz", true)] {
            let (mut g, mut c) = (vec![], vec![]);
            let mut next = Instant::now();
            for i in 0..420 {
                if pace { next += Duration::from_nanos(8_333_333); std::thread::sleep(next.saturating_duration_since(Instant::now())); }
                let t = Instant::now();
                submit(cb[1]);
                let wall = t.elapsed().as_secs_f64() * 1e3;
                let mut q = [0u64; 2];
                dev.get_query_pool_results(qp, 0, &mut q, vk::QueryResultFlags::TYPE_64 | vk::QueryResultFlags::WAIT).unwrap();
                if i >= 60 { g.push((q[1] - q[0]) as f64 * period / 1e6); c.push(wall); }
            }
            println!(" {label}");
            stats("GPU time", &mut g);
            stats("submit -> data on CPU", &mut c);
        }
        let mut f = vec![0x13, 0xAB, 0xA1, 0x5C, bs as u8, bs as u8, 1];
        for d in [w, h, 1] { f.extend(&d.to_le_bytes()[..3]); }
        f.extend(std::slice::from_raw_parts(out_p, out_size as usize));
        std::fs::write(&a[5], f).unwrap();
    }
}
