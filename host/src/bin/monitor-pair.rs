// Shows the pattern to draw on the device. Started by monitor-host, which says what to show on standard input:
// "name NAME", "pattern 0 4 8 ...", "wrong", "done". Closing the window cancels.
use adw::prelude::*;
use gtk::glib;
use libadwaita as adw;
use libadwaita::gtk;
use std::{cell::RefCell, io::BufRead, rc::Rc, sync::mpsc, time::Duration};

const PLACES: [&str; 9] = ["top left", "top", "top right", "left", "center", "right", "bottom left", "bottom", "bottom right"];

fn draw(a: &gtk::DrawingArea, c: &gtk::cairo::Context, w: i32, h: i32, dots: &[usize]) {
    let (cell, r) = (w.min(h) as f64 / 3.0, 16.0);
    let at = |d: usize| ((d % 3) as f64 * cell + cell / 2.0, (d / 3) as f64 * cell + cell / 2.0);
    let fg = a.color(); let accent = adw::StyleManager::default().accent_color_rgba();
    let set = |c: &gtk::cairo::Context, k: &gtk::gdk::RGBA, al: f64| c.set_source_rgba(k.red() as f64, k.green() as f64, k.blue() as f64, al);
    for d in 0..9 { let (x, y) = at(d); set(c, &fg, 0.25); c.arc(x, y, 5.0, 0.0, 7.0); let _ = c.fill(); }
    set(c, &accent, 1.0); c.set_line_width(6.0); c.set_line_join(gtk::cairo::LineJoin::Round);
    for &d in dots { let (x, y) = at(d); c.line_to(x, y); }
    let _ = c.stroke();
    // Numbered, because the direction matters and the line may cross itself
    for (i, &d) in dots.iter().enumerate() {
        let (x, y) = at(d); set(c, &accent, 1.0); c.new_path(); c.arc(x, y, r, 0.0, 7.0); let _ = c.fill();
        let l = a.create_pango_layout(Some(&(i + 1).to_string())); let (tw, th) = l.pixel_size();
        c.set_source_rgb(1.0, 1.0, 1.0); c.move_to(x - tw as f64 / 2.0, y - th as f64 / 2.0); pangocairo::functions::show_layout(c, &l);
    }
}

fn build(app: &adw::Application) {
    let dots: Rc<RefCell<Vec<usize>>> = Rc::default();
    let area = gtk::DrawingArea::builder().content_width(264).content_height(264).halign(gtk::Align::Center).accessible_role(gtk::AccessibleRole::Img).build();
    area.add_css_class("heading");
    area.set_draw_func(glib::clone!(#[strong] dots, move |a, c, w, h| draw(a, c, w, h, &dots.borrow())));
    let page = adw::StatusPage::builder().title("Draw This Pattern").child(&area).build();
    let bar = adw::ToolbarView::builder().content(&page).build(); bar.add_top_bar(&adw::HeaderBar::new());
    let win = adw::ApplicationWindow::builder().application(app).title("Pair Device").default_width(420).default_height(540).content(&bar).build();

    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || for l in std::io::stdin().lock().lines().map_while(Result::ok) { if tx.send(l).is_err() { break } });
    let name = RefCell::new("your device".to_string());
    glib::timeout_add_local(Duration::from_millis(30), glib::clone!(#[weak] win, #[upgrade_or] glib::ControlFlow::Break, move || loop {
        let l = match rx.try_recv() { Ok(l) => l, Err(mpsc::TryRecvError::Empty) => return glib::ControlFlow::Continue, Err(_) => { win.close(); return glib::ControlFlow::Break } };
        let (cmd, arg) = l.split_once(' ').unwrap_or((&l, ""));
        match cmd {
            "name" => { if !arg.is_empty() { name.replace(arg.to_string()); }
                page.set_description(Some(&format!("Draw it on {} to use it as a monitor. You only need to do this once.", glib::markup_escape_text(&name.borrow())))); }
            "pattern" => {
                let v: Vec<usize> = arg.split(' ').filter_map(|d| d.parse().ok()).filter(|d| *d < 9).collect();
                let label = v.iter().map(|&d| PLACES[d]).collect::<Vec<_>>().join(", ");
                area.update_property(&[gtk::accessible::Property::Label(&format!("Dots in order: {label}"))]);
                dots.replace(v); area.queue_draw(); win.present();
            }
            "wrong" => { page.set_title("Try Again"); page.set_description(Some("That pattern didn’t match. Here’s a new one to draw.")); }
            "done" => {
                page.set_child(gtk::Widget::NONE); page.set_icon_name(Some("object-select-symbolic")); page.set_title("Paired");
                page.set_description(Some(&format!("{} will connect by itself from now on.", glib::markup_escape_text(&name.borrow()))));
                glib::timeout_add_local_once(Duration::from_millis(2500), glib::clone!(#[weak] win, move || win.close()));
                return glib::ControlFlow::Break
            }
            _ => {}
        }
    }));
}
fn main() -> glib::ExitCode {
    let app = adw::Application::builder().application_id("dev.monitor.Pair").flags(gtk::gio::ApplicationFlags::NON_UNIQUE).build();
    app.connect_activate(build); app.run_with_args(&[""; 0])
}
