use gtk::{glib, prelude::*};
use std::{cell::RefCell, rc::Rc, time::Instant};

pub fn vertical(spacing: i32) -> gtk::Box {
    gtk::Box::new(gtk::Orientation::Vertical, spacing)
}

pub fn horizontal(spacing: i32) -> gtk::Box {
    gtk::Box::new(gtk::Orientation::Horizontal, spacing)
}

pub fn label(text: &str, class: &str) -> gtk::Label {
    let label = gtk::Label::new(Some(text));
    label.set_xalign(0.);
    label.set_wrap(true);
    label.set_wrap_mode(gtk::pango::WrapMode::WordChar);
    if !class.is_empty() {
        label.add_css_class(class);
    }
    label
}

pub fn button(key: &str, class: &str) -> gtk::Button {
    let button = gtk::Button::with_label(&crate::i18n::tr(key));
    button.add_css_class(class);
    button
}

/// The page's top bar: its name and the window buttons, draggable.
pub fn header(name: &str) -> gtk::WindowHandle {
    let heading = horizontal(20);
    heading.add_css_class("page-header");
    let title = label(&crate::i18n::tr(name), "page-title");
    title.set_wrap(false);
    title.set_hexpand(true);
    heading.append(&title);
    heading.append(&crate::console::window_buttons());
    let handle = gtk::WindowHandle::new();
    handle.set_child(Some(&heading));
    handle
}

/// A list that folds to a narrow rail; pointer, keyboard focus or the rail button opens it over
/// the card, which keeps its place. While `held` says nothing is chosen it stays open: it is all
/// there is to see. The button stays at the top in both states.
pub fn sidebar(
    content: &impl IsA<gtk::Widget>,
    card: &impl IsA<gtk::Widget>,
    name: &str,
    held: impl Fn() -> bool + 'static,
) -> (gtk::Overlay, Rc<dyn Fn()>) {
    card.set_hexpand(true);
    card.set_margin_start(68);
    content.set_size_request(300, -1);
    content.set_vexpand(true);
    if let Some(scrolled) = content.dynamic_cast_ref::<gtk::ScrolledWindow>() {
        // Wheel and touch still scroll it; the bar would only crowd a narrow panel.
        scrolled.set_vscrollbar_policy(gtk::PolicyType::External);
    }
    let rail = gtk::Button::builder()
        .child(&crate::icons::widget(crate::icons::Icon::Sidebar, 18))
        .build();
    rail.add_css_class("sidebar-rail");
    let show_list = crate::i18n::tr("Show the list");
    rail.set_tooltip_text(Some(&show_list));
    rail.update_property(&[gtk::accessible::Property::Label(&show_list)]);
    let title = label(name, "sidebar-title");
    title.set_wrap(false);
    let top = horizontal(4);
    top.append(&rail);
    top.append(&title);
    let panel = vertical(0);
    panel.add_css_class("sidebar");
    panel.set_halign(gtk::Align::Start);
    panel.append(&top);
    panel.append(content);
    // Shown or hidden at once: an animated width leaves moments where the pointer is outside the
    // panel it just entered, and the leave closes it again.
    let place = {
        let (content, title) = (content.upcast_ref::<gtk::Widget>().downgrade(), title.downgrade());
        move |open: bool| {
            if let (Some(content), Some(title)) = (content.upgrade(), title.upgrade()) {
                content.set_visible(open);
                title.set_visible(open);
            }
        }
    };
    place(held());
    // Closing waits a moment, and coming back in cancels it, so passing over an edge does not
    // flicker.
    let pending: Rc<RefCell<Option<glib::SourceId>>> = Rc::default();
    let show = {
        let (held, place) = (Rc::new(held), Rc::new(place));
        Rc::new(move |open: bool| {
            if let Some(source) = pending.borrow_mut().take() {
                source.remove();
            }
            if open {
                place(true);
                return;
            }
            let (slot, held, place) = (pending.clone(), held.clone(), place.clone());
            *pending.borrow_mut() = Some(glib::timeout_add_local_once(
                std::time::Duration::from_millis(250),
                move || {
                    slot.borrow_mut().take();
                    place(held());
                },
            ));
        })
    };
    // The button only opens: the pointer already opened the list on its way to the button, and a
    // toggle would close it under the click.
    let open = show.clone();
    rail.connect_clicked(move |_| open(true));
    let pointer = gtk::EventControllerMotion::new();
    let open = show.clone();
    pointer.connect_enter(move |_, _, _| open(true));
    let close = show.clone();
    pointer.connect_leave(move |_| close(false));
    panel.add_controller(pointer.clone());
    let focus = gtk::EventControllerFocus::new();
    let open = show.clone();
    focus.connect_enter(move |_| open(true));
    let leave = show.clone();
    focus.connect_leave(move |_| leave(false));
    panel.add_controller(focus);
    let overlay = gtk::Overlay::builder()
        .child(card)
        .hexpand(true)
        .vexpand(true)
        .build();
    overlay.add_overlay(&panel);
    // For a choice made from outside the list (loaded on opening): it closes unless in use.
    let settle = Rc::new(move || {
        if !pointer.contains_pointer() {
            show(false);
        }
    });
    (overlay, settle)
}

pub fn scroll(child: &impl IsA<gtk::Widget>) -> gtk::ScrolledWindow {
    gtk::ScrolledWindow::builder()
        .child(child)
        .vexpand(true)
        .hscrollbar_policy(gtk::PolicyType::Never)
        .build()
}

pub fn clear(parent: &gtk::Box) {
    while let Some(child) = parent.first_child() {
        parent.remove(&child);
    }
}

pub fn timing(action: &str, started: Instant) {
    if std::env::var_os("WYSS_WS_TIMING").is_some() {
        eprintln!("{action} {:.2} ms", started.elapsed().as_secs_f64() * 1000.);
    }
}

pub fn rail_item(button: &impl IsA<gtk::Button>, icon: &str, key: &str) -> gtk::Label {
    let button = button.upcast_ref::<gtk::Button>();
    let title = crate::i18n::tr(key);
    let row = horizontal(8);
    row.append(&gtk::Image::from_icon_name(icon));
    let caption = single_line(&title, "");
    row.append(&caption);
    button.set_child(Some(&row));
    button.set_tooltip_text(Some(&title));
    button.update_property(&[gtk::accessible::Property::Label(&title)]);
    button.add_css_class("flat");
    caption
}

pub fn single_line(text: &str, class: &str) -> gtk::Label {
    let label = label(text, class);
    label.set_wrap(false);
    label.set_ellipsize(gtk::pango::EllipsizeMode::End);
    label.set_single_line_mode(true);
    label
}
