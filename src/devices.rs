//! What the menu bar's Bluetooth and Screen Mirroring items show: the paired Bluetooth
//! devices, which are connected and how charged they are, and whether the screens show the
//! same picture.

use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::mpsc::{Sender, channel};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use crate::focus::State;
use windows::Devices::Bluetooth::{BluetoothDevice, BluetoothLEDevice};
use windows::Devices::Enumeration::{DeviceInformation, DeviceInformationKind};
use windows::Devices::Radios::{Radio, RadioKind, RadioState};
use windows::Win32::Devices::DeviceAndDriverInstallation::{
    CM_GETIDLIST_FILTER_ENUMERATOR, CM_GETIDLIST_FILTER_PRESENT, CM_Get_DevNode_PropertyW,
    CM_Get_Device_ID_List_SizeW, CM_Get_Device_ID_ListW, CM_LOCATE_DEVNODE_NORMAL,
    CM_Locate_DevNodeW, CR_BUFFER_SMALL, CR_SUCCESS,
};
use windows::Win32::Devices::Display::{
    DISPLAYCONFIG_TOPOLOGY_CLONE, DISPLAYCONFIG_TOPOLOGY_ID, GetDisplayConfigBufferSizes,
    QDC_DATABASE_CURRENT, QueryDisplayConfig, SDC_APPLY, SDC_TOPOLOGY_CLONE, SDC_TOPOLOGY_EXTEND,
    SetDisplayConfig,
};
use windows::Win32::Devices::Properties::{DEVPROP_TYPE_BYTE, DEVPROPTYPE};
use windows::Win32::Foundation::{DEVPROPKEY, ERROR_SUCCESS, HWND, LPARAM, WPARAM};
use windows::Win32::System::Com::{COINIT_MULTITHREADED, CoInitializeEx};
use windows::Win32::UI::WindowsAndMessaging::{GetSystemMetrics, PostMessageW, SM_CMONITORS};
use windows::core::{GUID, HSTRING, IInspectable, Interface, PCWSTR, w};

/// Asked of Windows about each paired device.
const CONNECTED: &str = "System.Devices.Aep.IsConnected";
const ADDRESS: &str = "System.Devices.Aep.DeviceAddress";
/// What kind of device it says it is: the first two of a classic one, the last of an LE one.
const MAJOR: &str = "System.Devices.Aep.Bluetooth.Cod.Major";
const MINOR: &str = "System.Devices.Aep.Bluetooth.Cod.Minor";
const APPEARANCE: &str = "System.Devices.Aep.Bluetooth.Le.Appearance";

/// The charge Windows keeps on a Bluetooth device's node, as its own settings show it.
const BATTERY: DEVPROPKEY = DEVPROPKEY {
    fmtid: GUID::from_u128(0x104EA319_6EE2_4701_BD47_8DDBF425BBE5),
    pid: 2,
};

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Bluetooth {
    /// Whether the radio is on; None on a computer without one.
    pub on: Option<bool>,
    pub devices: Vec<Device>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Device {
    pub name: String,
    pub connected: bool,
    /// The charge in percent, of a connected device that tells it.
    pub battery: Option<u8>,
    pub kind: Kind,
}

/// What a device is, for the icon it goes by. In the order the menu bar shows them, right to
/// left.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Kind {
    Mouse,
    Keyboard,
    Headphones,
    Speaker,
    Controller,
    Phone,
    /// Anything else, or a device that doesn't say.
    Other,
}

impl Kind {
    pub const ALL: [Kind; 7] = [
        Kind::Mouse,
        Kind::Keyboard,
        Kind::Headphones,
        Kind::Speaker,
        Kind::Controller,
        Kind::Phone,
        Kind::Other,
    ];

    /// From the class of a classic device, or the appearance of a Low Energy one, as the
    /// Bluetooth numbers list them.
    fn of(major: Option<u32>, minor: Option<u32>, appearance: Option<u32>) -> Self {
        const PHONE: u32 = 2;
        const AUDIO: u32 = 4;
        const PERIPHERAL: u32 = 5;
        match (major, minor.unwrap_or(0)) {
            (Some(PHONE), _) => return Self::Phone,
            // A headset, hands-free or headphones.
            (Some(AUDIO), 1 | 2 | 6) => return Self::Headphones,
            // A loudspeaker, portable or car audio, or hi-fi.
            (Some(AUDIO), 5 | 7 | 8 | 10) => return Self::Speaker,
            // A keyboard with a pad counts as a keyboard.
            (Some(PERIPHERAL), minor) if minor & 0x10 != 0 => return Self::Keyboard,
            (Some(PERIPHERAL), minor) if minor & 0x20 != 0 => return Self::Mouse,
            // A joystick or gamepad.
            (Some(PERIPHERAL), minor) if matches!(minor & 0x0F, 1 | 2) => return Self::Controller,
            _ => {}
        }
        let appearance = appearance.unwrap_or(0);
        match (appearance >> 6, appearance & 0x3F) {
            (0x01, _) => Self::Phone,
            (0x0F, 1) => Self::Keyboard,
            (0x0F, 2) => Self::Mouse,
            (0x0F, 3 | 4) => Self::Controller,
            // What takes in sound: speakers and soundbars.
            (0x21, _) => Self::Speaker,
            // The wearable audio devices: earbuds, headsets and headphones.
            (0x25, _) => Self::Headphones,
            _ => Self::Other,
        }
    }
}

impl Bluetooth {
    /// What the menu bar shows, right to left: the lowest charge of each kind of device.
    pub fn charges(&self) -> Vec<(Kind, u8)> {
        if self.on != Some(true) {
            return Vec::new();
        }
        Kind::ALL
            .into_iter()
            .filter_map(|kind| {
                let of_kind = self.devices.iter().filter(|d| d.kind == kind);
                Some((kind, of_kind.filter_map(|d| d.battery).min()?))
            })
            .collect()
    }

    /// The connected devices that tell their charge, each with it, in the order listed.
    pub fn charged(&self) -> Vec<(&Device, u8)> {
        let on = self.on == Some(true);
        self.devices
            .iter()
            .filter(|d| on && d.connected)
            .filter_map(|d| Some((d, d.battery?)))
            .collect()
    }
}

/// What to read: only what an item in the bar asks for.
#[derive(Clone, Copy, Debug, Default)]
pub struct Wanted {
    pub bluetooth: bool,
    pub mirroring: bool,
    pub focus: bool,
    /// The charges of Bluetooth devices, for their own items.
    pub charges: bool,
}

/// What was last read.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Seen {
    pub bluetooth: Bluetooth,
    /// The screens show the same picture.
    pub duplicating: bool,
    /// Do Not Disturb; None until read, or where Windows won't say.
    pub focus: Option<State>,
}

/// What has just happened, for the island to say.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct News {
    /// A device has connected.
    pub connected: Option<Device>,
    /// Do Not Disturb was switched on or off.
    pub focus: Option<bool>,
}

static NEWS: Mutex<News> = Mutex::new(News {
    connected: None,
    focus: None,
});

/// What has happened since this was last asked.
pub fn take_news() -> News {
    std::mem::take(&mut *NEWS.lock().unwrap_or_else(|e| e.into_inner()))
}

/// The most time between two looks for what's different to have just happened: they're three
/// seconds apart while anything asks for them.
const LATELY: Duration = Duration::from_secs(20);
/// Devices that connect this soon after the first look were on their way as the PC started.
const STARTING: Duration = Duration::from_secs(20);

/// Tells what has just happened from one look after another.
#[derive(Default)]
struct Watch {
    started: Option<Instant>,
    /// When the devices were last looked at, the names of those connected, and whether they were
    /// listed: with no charge to read they aren't, for the charges alone.
    devices: Option<(Instant, Vec<String>, bool)>,
    /// When Do Not Disturb was last looked at, and whether it was on.
    focus: Option<(Instant, bool)>,
}

impl Watch {
    /// The device that has connected since the last look; headphones before any other.
    fn devices(&mut self, seen: &Bluetooth, now: Instant) -> Option<Device> {
        let started = *self.started.get_or_insert(now);
        let listed = seen.on.is_some() || !seen.devices.is_empty();
        let connected = seen.devices.iter().filter(|d| d.connected);
        let names = connected.clone().map(|d| d.name.clone()).collect();
        let (at, before, were_listed) = self.devices.replace((now, names, listed))?;
        if now - at > LATELY || now - started < STARTING {
            return None;
        }
        connected
            // Nobody had listed the others: they may have been there all along.
            .filter(|d| !before.contains(&d.name) && (were_listed || d.battery.is_some()))
            .min_by_key(|d| d.kind != Kind::Headphones)
            .cloned()
    }

    /// Whether Do Not Disturb went on or off since the last look, and which.
    fn focus(&mut self, state: Option<State>, now: Instant) -> Option<bool> {
        let on = state? != State::Off;
        let (at, before) = self.focus.replace((now, on))?;
        (on != before && now - at <= LATELY).then_some(on)
    }
}

/// How long a listing made for the charges alone stands while they stay the same.
const RELIST: Duration = Duration::from_secs(10);

static SEEN: Mutex<Option<Seen>> = Mutex::new(None);
static WORKER: OnceLock<Sender<Request>> = OnceLock::new();
/// How many switches of Do Not Disturb the worker still has to carry out.
static SWITCHING: AtomicU32 = AtomicU32::new(0);

enum Request {
    /// What to read, and where to post which message if it changed; 0 to post none.
    Read(Wanted, isize, u32),
    /// Switch Do Not Disturb.
    Focus(bool),
}

pub fn seen() -> Seen {
    let kept = SEEN.lock().unwrap_or_else(|e| e.into_inner());
    kept.clone().unwrap_or_default()
}

/// Switches Do Not Disturb, and takes it to have worked until it's next read.
pub fn set_focus(on: bool) {
    let mut kept = SEEN.lock().unwrap_or_else(|e| e.into_inner());
    let state = if on { State::On } else { State::Off };
    kept.get_or_insert_default().focus = Some(state);
    SWITCHING.fetch_add(1, Ordering::Relaxed);
    drop(kept);
    let _ = worker().send(Request::Focus(on));
}

/// Reads what's `wanted` on a thread of its own, as Windows can take a while to answer, and
/// posts `message` to `notify` if anything changed.
pub fn refresh(wanted: Wanted, notify: HWND, message: u32) {
    if wanted.bluetooth || wanted.mirroring || wanted.focus || wanted.charges {
        let _ = worker().send(Request::Read(wanted, notify.0 as isize, message));
    }
}

/// The thread that asks Windows: nothing it waits for holds up the Dock or the menu bar.
fn worker() -> &'static Sender<Request> {
    WORKER.get_or_init(|| {
        let (send, asked) = channel::<Request>();
        std::thread::spawn(move || {
            let _ = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
            // The charges as the devices were last listed, and when.
            let mut listed: Option<(Vec<(String, u8)>, Instant)> = None;
            let mut watch = Watch::default();
            let (mut notify, mut message) = (0, 0);
            while let Ok(first) = asked.recv() {
                // Whatever has piled up is read once.
                let mut wanted = Wanted::default();
                let mut news = News::default();
                for request in std::iter::once(first).chain(asked.try_iter()) {
                    match request {
                        Request::Focus(on) => {
                            if crate::focus::set(on) {
                                // However long ago it was last looked at.
                                watch.focus = Some((Instant::now(), on));
                                news.focus = Some(on);
                            }
                            SWITCHING.fetch_sub(1, Ordering::Relaxed);
                        }
                        Request::Read(more, to, what) => {
                            wanted.bluetooth |= more.bluetooth;
                            wanted.mirroring |= more.mirroring;
                            wanted.focus |= more.focus;
                            wanted.charges |= more.charges;
                            if to != 0 {
                                (notify, message) = (to, what);
                            }
                        }
                    }
                }
                let mut found = seen();
                if wanted.bluetooth || wanted.charges {
                    let charges = charges();
                    // For the charges alone, the devices are only listed once one has told
                    // its own, and not at every tick: what a disconnected one last told can
                    // stay on the PC.
                    let due = listed
                        .as_ref()
                        .is_none_or(|(before, at)| *before != charges || at.elapsed() >= RELIST);
                    if wanted.bluetooth || !charges.is_empty() && due {
                        found.bluetooth = look(&charges);
                        listed = Some((charges, Instant::now()));
                    } else if charges.is_empty() {
                        found.bluetooth = Bluetooth::default();
                        listed = None;
                    }
                    news.connected = watch.devices(&found.bluetooth, Instant::now());
                }
                if wanted.mirroring {
                    found.duplicating = duplicating();
                }
                if wanted.focus {
                    found.focus = crate::focus::state();
                    // Read before a switch that's still to be carried out, it says how it was.
                    if SWITCHING.load(Ordering::Relaxed) > 0 {
                        found.focus = seen().focus;
                    }
                    news.focus = watch.focus(found.focus, Instant::now()).or(news.focus);
                }
                let changed = found != seen();
                if changed {
                    *SEEN.lock().unwrap_or_else(|e| e.into_inner()) = Some(found);
                }
                let happened = news != News::default();
                if happened {
                    let mut kept = NEWS.lock().unwrap_or_else(|e| e.into_inner());
                    kept.connected = news.connected.or(kept.connected.take());
                    kept.focus = news.focus.or(kept.focus);
                }
                if (changed || happened) && notify != 0 {
                    let notify = HWND(notify as *mut _);
                    let _ = unsafe { PostMessageW(Some(notify), message, WPARAM(0), LPARAM(0)) };
                }
            }
        });
        send
    })
}

fn look(charges: &[(String, u8)]) -> Bluetooth {
    let on = Radio::GetRadiosAsync()
        .and_then(|op| op.join())
        .ok()
        .and_then(|radios| {
            (0..radios.Size().unwrap_or(0))
                .filter_map(|i| radios.GetAt(i).ok())
                .filter(|r| r.Kind().is_ok_and(|k| k == RadioKind::Bluetooth))
                .map(|r| r.State().is_ok_and(|state| state == RadioState::On))
                .reduce(|a, b| a || b)
        });
    let mut devices: Vec<Device> = Vec::new();
    // Older devices and Low Energy ones are listed apart; some are both.
    for selector in [
        BluetoothDevice::GetDeviceSelectorFromPairingState(true),
        BluetoothLEDevice::GetDeviceSelectorFromPairingState(true),
    ] {
        for found in selector
            .ok()
            .and_then(|s| paired(s, charges))
            .unwrap_or_default()
        {
            match devices.iter_mut().find(|d| d.name == found.name) {
                Some(device) => {
                    device.connected |= found.connected;
                    device.battery = device.battery.or(found.battery);
                    // One of its two listings may not say what it is.
                    if device.kind == Kind::Other {
                        device.kind = found.kind;
                    }
                }
                None => devices.push(found),
            }
        }
    }
    // What's left over from the last time it was connected says nothing now.
    for device in devices.iter_mut().filter(|d| !d.connected) {
        device.battery = None;
    }
    // Connected ones first, then by name, as macOS lists them.
    devices.sort_by(|a, b| {
        b.connected
            .cmp(&a.connected)
            .then_with(|| a.name.cmp(&b.name))
    });
    Bluetooth { on, devices }
}

fn paired(selector: HSTRING, charges: &[(String, u8)]) -> Option<Vec<Device>> {
    let wanted = windows::Foundation::Collections::IVector::<HSTRING>::from(
        [CONNECTED, ADDRESS, MAJOR, MINOR, APPEARANCE]
            .map(HSTRING::from)
            .to_vec(),
    );
    let found = DeviceInformation::FindAllAsyncWithKindAqsFilterAndAdditionalProperties(
        &selector,
        &wanted,
        DeviceInformationKind::AssociationEndpoint,
    )
    .and_then(|op| op.join())
    .ok()?;
    Some(
        (0..found.Size().unwrap_or(0))
            .filter_map(|i| found.GetAt(i).ok())
            .filter_map(|device| {
                let name = device.Name().ok()?.to_string_lossy();
                let property = |key| {
                    device
                        .Properties()
                        .and_then(|p| p.Lookup(&HSTRING::from(key)))
                        .ok()
                };
                let connected = property(CONNECTED).is_some_and(|value| boolean(&value));
                let battery = property(ADDRESS)
                    .and_then(|value| string(&value))
                    .and_then(|address| charge(charges, &address));
                let kind = Kind::of(
                    property(MAJOR).and_then(|value| number(&value)),
                    property(MINOR).and_then(|value| number(&value)),
                    property(APPEARANCE).and_then(|value| number(&value)),
                );
                (!name.is_empty()).then_some(Device {
                    name,
                    connected,
                    battery,
                    kind,
                })
            })
            .collect(),
    )
}

/// The charge of the device at `address`, written as "aa:bb:cc:dd:ee:ff".
fn charge(charges: &[(String, u8)], address: &str) -> Option<u8> {
    let address = address.replace(':', "").to_ascii_uppercase();
    charges
        .iter()
        .find(|(a, _)| *a == address)
        .map(|&(_, percent)| percent)
}

/// The Bluetooth address in a device node's ID: after "DEV_" on the device itself, and at
/// the end, before "_C00000000", on one of its services.
fn address_in(id: &str) -> Option<String> {
    let id = id.to_ascii_uppercase();
    let mut parts = id.split('\\').skip(1);
    let (device, instance) = (parts.next()?, parts.next()?);
    let address = match device.strip_prefix("DEV_") {
        Some(address) => address,
        None => instance.rsplit('&').next()?.split('_').next()?,
    };
    let ours = address.len() == 12 && address.chars().all(|c| c.is_ascii_hexdigit());
    ours.then(|| address.to_owned())
}

/// Each Bluetooth address that Windows has a charge for.
fn charges() -> Vec<(String, u8)> {
    let mut charges = Vec::new();
    // Older devices and Low Energy ones hang off different buses.
    for bus in [w!("BTHENUM"), w!("BTHLE")] {
        for id in present(bus) {
            let wide: Vec<u16> = id.encode_utf16().chain([0]).collect();
            if let Some(address) = address_in(&id)
                && let Some(percent) = node_charge(PCWSTR(wide.as_ptr()))
            {
                charges.push((address, percent));
            }
        }
    }
    charges
}

/// The IDs of the device nodes on `bus` that are there now.
fn present(bus: PCWSTR) -> Vec<String> {
    let flags = CM_GETIDLIST_FILTER_ENUMERATOR | CM_GETIDLIST_FILTER_PRESENT;
    let mut list;
    loop {
        let mut length = 0;
        if unsafe { CM_Get_Device_ID_List_SizeW(&mut length, bus, flags) } != CR_SUCCESS {
            return Vec::new();
        }
        list = vec![0u16; length as usize];
        // A device may arrive between the two calls: then the size is asked again.
        match unsafe { CM_Get_Device_ID_ListW(bus, &mut list, flags) } {
            CR_SUCCESS => break,
            CR_BUFFER_SMALL => continue,
            _ => return Vec::new(),
        }
    }
    list.split(|&c| c == 0)
        .filter(|id| !id.is_empty())
        .map(String::from_utf16_lossy)
        .collect()
}

fn node_charge(id: PCWSTR) -> Option<u8> {
    let mut node = 0;
    if unsafe { CM_Locate_DevNodeW(&mut node, id, CM_LOCATE_DEVNODE_NORMAL) } != CR_SUCCESS {
        return None;
    }
    let (mut kind, mut percent, mut size) = (DEVPROPTYPE::default(), 0u8, 1);
    let read = unsafe {
        CM_Get_DevNode_PropertyW(node, &BATTERY, &mut kind, Some(&mut percent), &mut size, 0)
    };
    (read == CR_SUCCESS && kind == DEVPROP_TYPE_BYTE && percent <= 100).then_some(percent)
}

fn number(value: &IInspectable) -> Option<u32> {
    let value = value.cast::<windows::Foundation::IPropertyValue>();
    value.and_then(|v| v.GetUInt32()).ok()
}

fn string(value: &IInspectable) -> Option<String> {
    let value = value
        .cast::<windows::Foundation::IReference<HSTRING>>()
        .and_then(|v| v.Value());
    value.ok().map(|s| s.to_string_lossy())
}

fn boolean(value: &IInspectable) -> bool {
    value
        .cast::<windows::Foundation::IReference<bool>>()
        .and_then(|v| v.Value())
        .unwrap_or(false)
}

/// How many screens make up the desktop. Screens showing the same picture count once.
pub fn screens() -> i32 {
    unsafe { GetSystemMetrics(SM_CMONITORS) }
}

/// Whether the screens show the same picture, as Windows' "Duplicate" has them.
pub fn duplicating() -> bool {
    let (mut paths, mut modes) = (0, 0);
    let flags = QDC_DATABASE_CURRENT;
    if unsafe { GetDisplayConfigBufferSizes(flags, &mut paths, &mut modes) } != ERROR_SUCCESS {
        return false;
    }
    let mut path_list = vec![Default::default(); paths as usize];
    let mut mode_list = vec![Default::default(); modes as usize];
    let mut topology = DISPLAYCONFIG_TOPOLOGY_ID::default();
    let asked = unsafe {
        QueryDisplayConfig(
            flags,
            &mut paths,
            path_list.as_mut_ptr(),
            &mut modes,
            mode_list.as_mut_ptr(),
            Some(&mut topology),
        )
    };
    asked == ERROR_SUCCESS && topology == DISPLAYCONFIG_TOPOLOGY_CLONE
}

/// Shows the same picture on the screens, or one desktop across them, as Win+P does.
pub fn set_duplicating(duplicate: bool) {
    let topology = if duplicate {
        SDC_TOPOLOGY_CLONE
    } else {
        SDC_TOPOLOGY_EXTEND
    };
    // Windows takes a moment over it.
    std::thread::spawn(move || unsafe {
        SetDisplayConfig(None, None, SDC_APPLY | topology);
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[ignore = "reads this PC's Bluetooth and screens"]
    fn on_this_pc() {
        let _ = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
        let found = look(&charges());
        println!(
            "radio {:?}, {} paired, {} connected; screens {}, duplicating {}",
            found.on,
            found.devices.len(),
            found.devices.iter().filter(|d| d.connected).count(),
            screens(),
            duplicating()
        );
        for device in found.devices.iter().filter(|d| d.connected) {
            println!(
                "{}: {:?}, battery {:?}",
                device.name, device.kind, device.battery
            );
        }
    }

    #[test]
    fn each_kind_of_device_is_told_apart() {
        let classic = |major, minor| Kind::of(Some(major), Some(minor), None);
        assert_eq!(classic(2, 3), Kind::Phone);
        assert_eq!(classic(4, 1), Kind::Headphones);
        assert_eq!(classic(4, 6), Kind::Headphones);
        assert_eq!(classic(4, 5), Kind::Speaker);
        assert_eq!(classic(5, 0x20), Kind::Mouse);
        assert_eq!(classic(5, 0x10), Kind::Keyboard);
        assert_eq!(classic(5, 0x30), Kind::Keyboard);
        assert_eq!(classic(5, 0x02), Kind::Controller);
        assert_eq!(classic(1, 3), Kind::Other);
        let low_energy = |appearance| Kind::of(None, None, Some(appearance));
        assert_eq!(low_energy(0x040), Kind::Phone);
        assert_eq!(low_energy(0x3C1), Kind::Keyboard);
        assert_eq!(low_energy(0x3C2), Kind::Mouse);
        assert_eq!(low_energy(0x3C4), Kind::Controller);
        assert_eq!(low_energy(0x841), Kind::Speaker);
        assert_eq!(low_energy(0x941), Kind::Headphones);
        assert_eq!(low_energy(0), Kind::Other);
        assert_eq!(Kind::of(None, None, None), Kind::Other);
    }

    #[test]
    fn the_bar_shows_the_lowest_charge_of_each_kind() {
        let device = |kind, battery| Device {
            name: String::new(),
            connected: true,
            battery,
            kind,
        };
        let mut bluetooth = Bluetooth {
            on: Some(true),
            devices: vec![
                device(Kind::Headphones, Some(82)),
                device(Kind::Headphones, Some(40)),
                device(Kind::Mouse, None),
                device(Kind::Other, Some(10)),
            ],
        };
        assert_eq!(
            bluetooth.charges(),
            [(Kind::Headphones, 40), (Kind::Other, 10)]
        );
        bluetooth.on = Some(false);
        assert!(bluetooth.charges().is_empty());
    }

    #[test]
    fn the_battery_menu_lists_each_connected_device_that_tells_its_charge() {
        let device = |name: &str, connected, battery| Device {
            name: name.to_owned(),
            connected,
            battery,
            kind: Kind::Headphones,
        };
        let mut bluetooth = Bluetooth {
            on: Some(true),
            devices: vec![
                device("Buds", true, Some(82)),
                device("Cans", true, Some(40)),
                device("Mute", true, None),
                device("Away", false, Some(10)),
            ],
        };
        let listed: Vec<_> = bluetooth
            .charged()
            .into_iter()
            .map(|(d, percent)| (d.name.clone(), percent))
            .collect();
        assert_eq!(listed, [("Buds".to_owned(), 82), ("Cans".to_owned(), 40)]);
        bluetooth.on = Some(false);
        assert!(bluetooth.charged().is_empty());
    }

    fn bluetooth(connected: &[(&str, Kind, Option<u8>)], away: &[&str]) -> Bluetooth {
        let device = |name: &str, connected, kind, battery| Device {
            name: name.to_owned(),
            connected,
            battery,
            kind,
        };
        let here = connected
            .iter()
            .map(|&(n, kind, b)| device(n, true, kind, b));
        let away = away.iter().map(|n| device(n, false, Kind::Other, None));
        Bluetooth {
            on: Some(true),
            devices: here.chain(away).collect(),
        }
    }

    #[test]
    fn a_device_is_told_of_only_as_it_connects() {
        let start = Instant::now();
        let at = |seconds| start + Duration::from_secs(seconds);
        let mouse = ("Mouse", Kind::Mouse, None);
        let buds = ("Buds", Kind::Headphones, Some(80));
        let mut watch = Watch::default();
        let mut look = |seen: &Bluetooth, seconds| watch.devices(seen, at(seconds)).map(|d| d.name);
        let (alone, both) = (
            bluetooth(&[mouse], &["Buds"]),
            bluetooth(&[mouse, buds], &[]),
        );
        // There as Macbar starts, or on its way.
        assert_eq!(look(&bluetooth(&[], &["Mouse", "Buds"]), 0), None);
        assert_eq!(look(&alone, 3), None);
        for seconds in (6..30).step_by(3) {
            assert_eq!(look(&alone, seconds), None);
        }
        assert_eq!(look(&both, 30).as_deref(), Some("Buds"));
        assert_eq!(look(&both, 33), None, "once");
        assert_eq!(look(&alone, 36), None, "leaving is no news");
        // Nobody looked for a while: it may have come long ago.
        assert_eq!(look(&both, 90), None);
        // Two at once: the headphones.
        assert_eq!(look(&bluetooth(&[], &[]), 93), None);
        assert_eq!(look(&both, 96).as_deref(), Some("Buds"));
    }

    #[test]
    fn a_device_nobody_had_listed_is_not_taken_for_a_new_one() {
        let start = Instant::now();
        let at = |seconds| start + Duration::from_secs(seconds);
        let mut watch = Watch::default();
        // The charges alone are looked at, and nothing tells one.
        for seconds in (0..60).step_by(3) {
            assert_eq!(watch.devices(&Bluetooth::default(), at(seconds)), None);
        }
        // Control Center lists them all.
        let mouse = ("Mouse", Kind::Mouse, None);
        assert_eq!(watch.devices(&bluetooth(&[mouse], &[]), at(60)), None);
        // Back to the charges, one that tells its own has only just connected.
        assert_eq!(watch.devices(&Bluetooth::default(), at(63)), None);
        let buds = ("Buds", Kind::Headphones, Some(80));
        let came = watch.devices(&bluetooth(&[mouse, buds], &[]), at(66));
        assert_eq!(
            came.map(|d| (d.name, d.battery)),
            Some(("Buds".to_owned(), Some(80)))
        );
    }

    #[test]
    fn do_not_disturb_is_told_of_only_as_it_is_switched() {
        let start = Instant::now();
        let at = |seconds| start + Duration::from_secs(seconds);
        let mut watch = Watch::default();
        assert_eq!(
            watch.focus(Some(State::On), at(0)),
            None,
            "on from the start"
        );
        assert_eq!(watch.focus(Some(State::On), at(3)), None);
        assert_eq!(watch.focus(Some(State::Off), at(6)), Some(false));
        assert_eq!(watch.focus(None, at(9)), None, "Windows won't say");
        assert_eq!(watch.focus(Some(State::Held), at(12)), Some(true));
        assert_eq!(watch.focus(Some(State::On), at(15)), None, "still on");
        assert_eq!(watch.focus(Some(State::Off), at(90)), None, "some time ago");
    }

    #[test]
    fn a_device_nodes_address_is_read_from_its_id() {
        let device = r"BTHLE\DEV_e85a8b3a16b1\8&1f2&0&e85a8b3a16b1";
        assert_eq!(address_in(device).as_deref(), Some("E85A8B3A16B1"));
        let service = r"BTHENUM\{0000111E-0000-1000-8000-00805F9B34FB}_LOCALMFG&0046\B&62612BF&3&41AA00FBE4F3_C00000000";
        assert_eq!(address_in(service).as_deref(), Some("41AA00FBE4F3"));
        assert_eq!(address_in(r"BTHENUM\{0000}_X\no-address"), None);
        assert_eq!(address_in("BTHENUM"), None);
        let charges = [("41AA00FBE4F3".to_owned(), 80)];
        assert_eq!(charge(&charges, "41:aa:00:fb:e4:f3"), Some(80));
        assert_eq!(charge(&charges, "41:aa:00:fb:e4:f4"), None);
    }
}
