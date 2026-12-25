//! Drags over the client's windows, for whoever asks to hear of them.
//!
//! Not in the original crate: see `CHICXULUB.md`.

use std::sync::{Mutex, PoisonError};

pub use sctk::data_device_manager::data_offer::DragOffer;
use sctk::reexports::client::protocol::wl_data_device::WlDataDevice;
pub use sctk::reexports::client::protocol::wl_data_device_manager::DndAction;
use sctk::reexports::client::{Connection, Proxy};

use sctk::data_device_manager::data_device::DataDeviceData;

/// What a drag did. Positions are in the surface's own coordinates.
#[derive(Debug)]
pub enum Event {
    /// It came over a surface, which is the address of its `wl_surface`.
    Enter { offer: DragOffer, surface: usize, x: f64, y: f64 },
    /// It moved.
    Motion { x: f64, y: f64 },
    /// It left, or was called off. Its offer is gone.
    Leave,
    /// It was let go of. The offer is the listener's to destroy.
    Drop { offer: DragOffer },
}

type Listener = Box<dyn FnMut(Event) + Send>;

static LISTENER: Mutex<Option<Listener>> = Mutex::new(None);

/// Has every drag told to `listener`, in place of the one before. It is called
/// on the clipboard's thread, so it must not wait for anything.
pub fn listen(listener: impl FnMut(Event) + Send + 'static) {
    *LISTENER.lock().unwrap_or_else(PoisonError::into_inner) = Some(Box::new(listener));
}

/// Sends what was asked of an offer from another thread than the clipboard's.
pub fn flush(offer: &DragOffer) {
    if let Some(backend) = offer.inner().backend().upgrade() {
        let _ = Connection::from_backend(backend).flush();
    }
}

pub(crate) fn tell(event: Event) {
    if let Some(listener) = LISTENER.lock().unwrap_or_else(PoisonError::into_inner).as_mut() {
        listener(event);
    }
}

pub(crate) fn offer(device: &WlDataDevice) -> Option<DragOffer> {
    device.data::<DataDeviceData>()?.drag_offer()
}
