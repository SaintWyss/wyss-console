mod enroll;
mod library;
mod model;
mod view;

pub const CSS: &str = include_str!("arsenal.css");
pub use enroll::start as start_enroll;
pub use view::{for_phone, sheet_for_phone, build, build_sync, refresh_page};

/// Applies what the owner's other computers changed while a window is open, whatever page it shows.
pub fn start_sync() {
    gtk::glib::spawn_future_local(async {
        let mut stamp = None;
        loop {
            let Ok((next, _)) =
                gtk::gio::spawn_blocking(move || library::sync_if_changed(stamp.take())).await
            else {
                break;
            };
            stamp = next;
            gtk::glib::timeout_future_seconds(15).await;
        }
    });
}
