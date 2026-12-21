//! Tells the app when audio devices appear or disappear, and when the default output's source
//! changes (headphones plugged into the built-in jack), so the local outputs can be refreshed
//! without restarting.

use std::collections::BTreeSet;
use std::ffi::c_void;
use std::sync::Mutex;

type AudioObjectID = u32;
type OSStatus = i32;

const SYSTEM_OBJECT: AudioObjectID = 1;

const fn four_cc(code: &[u8; 4]) -> u32 {
    ((code[0] as u32) << 24) | ((code[1] as u32) << 16) | ((code[2] as u32) << 8) | (code[3] as u32)
}

#[repr(C)]
struct PropertyAddress {
    selector: u32,
    scope: u32,
    element: u32,
}

type ListenerProc = extern "C" fn(AudioObjectID, u32, *const PropertyAddress, *mut c_void) -> OSStatus;

#[link(name = "CoreAudio", kind = "framework")]
extern "C" {
    fn AudioObjectAddPropertyListener(
        object: AudioObjectID,
        address: *const PropertyAddress,
        listener: ListenerProc,
        client_data: *mut c_void,
    ) -> OSStatus;

    fn AudioObjectGetPropertyData(
        object: AudioObjectID,
        address: *const PropertyAddress,
        qualifier_size: u32,
        qualifier: *const c_void,
        size: *mut u32,
        data: *mut c_void,
    ) -> OSStatus;
}

/// The output devices whose source is already watched, so each is listened to once.
static WATCHED_OUTPUTS: Mutex<BTreeSet<AudioObjectID>> = Mutex::new(BTreeSet::new());

/// Calls `on_change` whenever the set of audio devices changes, or the default output's source
/// changes. The callback runs on a Core Audio thread, so it should only hand work off. It stays
/// registered until the app exits.
pub fn watch(on_change: impl Fn() + Send + Sync + 'static) -> Result<(), String> {
    let callback: Box<dyn Fn() + Send + Sync> = Box::new(on_change);
    let client = Box::into_raw(Box::new(callback)) as *mut c_void;
    let devices = PropertyAddress {
        selector: four_cc(b"dev#"),
        scope: four_cc(b"glob"),
        element: 0,
    };
    let default_output = PropertyAddress {
        selector: four_cc(b"dOut"),
        scope: four_cc(b"glob"),
        element: 0,
    };
    let status = unsafe { AudioObjectAddPropertyListener(SYSTEM_OBJECT, &devices, devices_changed, client) };
    if status != 0 {
        return Err(format!("could not watch for audio devices (OSStatus {status})"));
    }
    let status = unsafe { AudioObjectAddPropertyListener(SYSTEM_OBJECT, &default_output, default_output_changed, client) };
    if status != 0 {
        return Err(format!("could not watch the default output (OSStatus {status})"));
    }
    watch_default_source(client);
    Ok(())
}

/// Listens to the source (headphones or speakers) of the current default output.
fn watch_default_source(client: *mut c_void) {
    let output_address = PropertyAddress {
        selector: four_cc(b"dOut"),
        scope: four_cc(b"glob"),
        element: 0,
    };
    let mut device: AudioObjectID = 0;
    let mut size = std::mem::size_of::<AudioObjectID>() as u32;
    let status = unsafe {
        AudioObjectGetPropertyData(
            SYSTEM_OBJECT,
            &output_address,
            0,
            std::ptr::null(),
            &mut size,
            &mut device as *mut AudioObjectID as *mut c_void,
        )
    };
    if status != 0 || device == 0 {
        return;
    }
    let mut watched = WATCHED_OUTPUTS.lock().unwrap_or_else(|e| e.into_inner());
    if !watched.insert(device) {
        return;
    }
    let source = PropertyAddress {
        selector: four_cc(b"ssrc"),
        scope: four_cc(b"outp"),
        element: 0,
    };
    // A device that cannot report its source is simply not watched for it.
    unsafe { AudioObjectAddPropertyListener(device, &source, devices_changed, client) };
}

fn fire(client: *mut c_void) {
    let callback = unsafe { &*(client as *const Box<dyn Fn() + Send + Sync>) };
    callback();
}

extern "C" fn devices_changed(
    _object: AudioObjectID,
    _count: u32,
    _addresses: *const PropertyAddress,
    client: *mut c_void,
) -> OSStatus {
    fire(client);
    0
}

extern "C" fn default_output_changed(
    _object: AudioObjectID,
    _count: u32,
    _addresses: *const PropertyAddress,
    client: *mut c_void,
) -> OSStatus {
    watch_default_source(client);
    fire(client);
    0
}

#[cfg(test)]
mod hardware_tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::time::Duration;

    static CHANGES: AtomicUsize = AtomicUsize::new(0);

    /// Needs Core Audio. Plug or unplug a device while it waits.
    /// Run with `cargo test -- --ignored --nocapture reports_device_changes`.
    #[test]
    #[ignore]
    fn reports_device_changes() {
        watch(|| {
            CHANGES.fetch_add(1, Ordering::SeqCst);
        })
        .expect("watch");
        std::thread::sleep(Duration::from_secs(20));
        println!("device list changes seen: {}", CHANGES.load(Ordering::SeqCst));
    }
}
