//! Shared discovery and consent for optional USB battery readers.
use crate::receivers::{MODELS, Model};
use std::fs;
use std::path::{Path, PathBuf};
use std::os::unix::ffi::OsStrExt;
use std::process::Command;

const HELPER: &str = "/usr/lib/digit/device-support";
pub const DISABLED: &str = "device_support_disabled";
const SHOWN: &str = "device_support_shown";
const DECLINED: &str = "device_support_declined";
pub const NOTICE: &str = "Apps in the active local session will have raw read and write access to USB receivers of this model.";
pub const LATER: &str = "You can enable support anytime in Settings → Accessories.";

impl Model {
    pub fn name(self) -> &'static str {
        match self {
            Self::BarracudaChroma => "Razer Barracuda X Chroma",
            Self::BarracudaXMacronix | Self::BarracudaXYsTech => "Razer Barracuda X (2022)",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum PreviousAccess {
    Digit,
    System,
}

fn previous_access(prefs: &toml::Table, model: Model) -> Option<PreviousAccess> {
    match prefs.get(DISABLED)?.get(model.key())?.as_str()? {
        "digit" => Some(PreviousAccess::Digit),
        "system" => Some(PreviousAccess::System),
        _ => None,
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Receiver {
    pub model: Model,
    pub node: PathBuf,
    pub id: String,
    consent: String,
    pub accessible: bool,
    pub managed: bool,
    // A removed Digit rule can leave its old ACL in place until unplug.
    disabled: Option<PreviousAccess>,
}

fn identity(model: Model, serial: &str, port: &str) -> (String, String) {
    let serial = serial.trim();
    let (v, p) = model.usb();
    let (device, consent) = if serial.trim_matches('0').is_empty() {
        (port, model.key().to_string())
    } else {
        (serial, format!("{}-{serial}", model.key()))
    };
    (format!("hid:0003:{v:08X}:{p:08X}:{device}"), consent)
}

pub fn connected() -> Vec<Receiver> {
    let mut out = Vec::new();
    let Ok(entries) = fs::read_dir("/sys/class/hidraw") else { return out };
    let prefs = crate::prefs::read();
    for entry in entries.flatten() {
        let Ok(info) = fs::read_to_string(entry.path().join("device/uevent")) else { continue };
        let Some(model) = MODELS.iter().copied().find(|m| m.matches(&info)) else { continue };
        let field = |key: &str| info.lines().find_map(|l| l.strip_prefix(key)).unwrap_or_default();
        // Leave receivers managed by a dedicated kernel battery driver to UPower.
        if model != Model::BarracudaChroma {
            if field("DRIVER=") != "hid-generic" { continue }
            let Ok(desc) = fs::read(entry.path().join("device/report_descriptor")) else { continue };
            let report = if model == Model::BarracudaXMacronix { 1 } else { 2 };
            if !desc.windows(3).any(|w| w == [6, 0, 0xff]) || !desc.windows(2).any(|w| w == [0x85, report]) {
                continue;
            }
        }
        let (id, consent) = identity(model, field("HID_UNIQ="), field("HID_PHYS="));
        let node = Path::new("/dev").join(entry.file_name());
        let Ok(path) = std::ffi::CString::new(node.as_os_str().as_bytes()) else { continue };
        // SAFETY: path is a live, NUL-terminated string. Discovery never opens the receiver.
        let accessible = unsafe { libc::access(path.as_ptr(), libc::R_OK | libc::W_OK) == 0 };
        let disabled = previous_access(&prefs, model);
        let managed = fs::read_to_string(model.path()).is_ok_and(|s| s == model.rule());
        out.push(Receiver { model, node, id, consent, accessible, managed, disabled });
    }
    out.sort_by(|a, b| a.id.cmp(&b.id));
    out
}

impl Receiver {
    pub fn enabled(&self) -> bool {
        self.disabled.is_none() && (self.accessible || self.managed)
    }

    pub fn changes_rule(&self, enable: bool) -> bool {
        if enable {
            !self.managed && (!self.accessible || self.disabled == Some(PreviousAccess::Digit))
        } else {
            self.managed
        }
    }

    fn save(&self, enable: bool) -> Result<(), String> {
        crate::prefs::update_table(DISABLED, |t| {
            if enable {
                t.remove(self.model.key());
            } else {
                t.insert(self.model.key().into(), if self.managed { "digit" } else { "system" }.into());
            }
        })
    }

    pub fn offer(&self, startup: bool) -> bool {
        Path::new(HELPER).is_file() && self.needs_consent(startup)
    }

    fn needs_consent(&self, startup: bool) -> bool {
        if self.disabled.is_some() || self.accessible || self.managed {
            return false;
        }
        let prefs = crate::prefs::read();
        let saved = |key: &str| prefs.get(key).and_then(|t| t.get(&self.consent)).and_then(|v| v.as_bool()).unwrap_or(false);
        !(saved(DECLINED) || startup && saved(SHOWN))
    }

    // Any prompt counts as discovery, including a hotplug before the startup timer.
    pub fn shown(&self) -> Result<(), String> {
        crate::prefs::update_table(SHOWN, |t| {
            t.insert(self.consent.clone(), true.into());
        })
    }

    pub fn decline(&self) -> Result<(), String> {
        crate::prefs::update_table(DECLINED, |t| {
            t.insert(self.consent.clone(), true.into());
        })
    }

    pub async fn change(&self, enable: bool) -> Result<&'static str, String> {
        let device = self.clone();
        gtk::gio::spawn_blocking(move || {
            let model = device.model;
            let Some(current) = connected().into_iter().find(|r| r.id == device.id) else {
                return Err("Receiver disconnected".into());
            };
            if current != device {
                return Err("Device access changed. Try again.".into());
            }
            if !device.changes_rule(enable) {
                device.save(enable)?;
                return Ok(if enable { "Battery support enabled" } else { "Battery support disabled" });
            }
            if !Path::new(HELPER).is_file() {
                return Err("Reinstall Digit to add the device support helper".into());
            }
            let status = Command::new("/usr/bin/pkexec").args(["--disable-internal-agent", HELPER, if enable { "enable" } else { "disable" }, model.key()])
                .status().map_err(|e| e.to_string())?;
            match status.code() {
                Some(0) => {
                    device.save(enable)?;
                    if !enable {
                        Ok("Battery support disabled. Reconnect the receiver to drop USB access.")
                    } else if connected().iter().any(|r| r.id == device.id && r.accessible) {
                        Ok("Battery support enabled")
                    } else {
                        Ok("Rule installed. Reconnect the USB receiver.")
                    }
                }
                Some(126 | 127) => Err("Authorization cancelled or denied".into()),
                _ => Err("Could not apply the device rule. Check Settings → Accessories.".into()),
            }
        }).await.map_err(|_| "Could not change device support".to_string())?
    }
}

#[test]
fn consent_follows_a_receiver_across_ports_and_ignores_placeholder_serials() {
    let m = Model::BarracudaChroma;
    assert_eq!(identity(m, "abc", "1"), identity(m, "abc", "2"));
    assert_ne!(identity(m, "abc", "1").1, identity(m, "xyz", "1").1);
    assert_eq!(identity(m, "0000", "1").1, identity(m, "", "2").1);
    assert_ne!(identity(m, "0000", "1").0, identity(m, "", "2").0);
}

/// Coalesce hotplug and uaccess changes so probing happens after udev has settled.
pub fn watch(refresh: impl Fn() + 'static) -> Option<gtk::gio::FileMonitor> {
    use gtk::{gio, glib, prelude::*};
    use std::rc::Rc;
    let monitor = gio::File::for_path("/dev").monitor_directory(gio::FileMonitorFlags::NONE, gio::Cancellable::NONE).ok()?;
    let pending = Rc::new(std::cell::Cell::new(false));
    let refresh = Rc::new(refresh);
    monitor.connect_changed(move |_, file, _, _| {
        if !file.basename().is_some_and(|b| b.to_string_lossy().starts_with("hidraw")) || pending.replace(true) {
            return;
        }
        let pending = pending.clone();
        let refresh = refresh.clone();
        glib::timeout_add_local_once(std::time::Duration::from_millis(600), move || {
            pending.set(false);
            refresh();
        });
    });
    Some(monitor)
}

#[test]
fn declining_is_persistent_per_receiver_and_preserves_broken_preferences() {
    if std::env::var_os("DIGIT_CONSENT_TEST").is_some() {
        let mut device = Receiver {
            model: Model::BarracudaChroma, node: "/dev/test".into(), id: "a".into(),
            consent: "one".into(), accessible: false, managed: false, disabled: None,
        };
        assert!(device.needs_consent(false));
        assert!(device.needs_consent(true));
        device.shown().unwrap();
        assert!(!device.needs_consent(true));
        assert!(device.needs_consent(false));
        device.decline().unwrap();
        assert!(!device.needs_consent(true));
        assert!(!device.needs_consent(false));
        device.consent = "two".into();
        assert!(device.needs_consent(true));
        assert!(device.needs_consent(false));
        device.accessible = true;
        assert!(!device.needs_consent(false));
        assert!(device.enabled());
        assert!(!device.changes_rule(false));
        device.save(false).unwrap();
        device.disabled = previous_access(&crate::prefs::read(), device.model);
        assert!(!device.enabled());
        assert!(!device.changes_rule(true));
        device.accessible = false;
        assert!(!device.needs_consent(false));
        assert!(device.changes_rule(true));
        device.save(true).unwrap();
        assert!(!crate::prefs::read().contains_key(DISABLED));
        device.disabled = None;
        device.managed = true;
        assert!(device.changes_rule(false));
        device.save(false).unwrap();
        device.managed = false;
        device.accessible = true;
        device.disabled = previous_access(&crate::prefs::read(), device.model);
        assert!(!device.enabled());
        assert!(device.changes_rule(true));
        assert!(!device.needs_consent(false));
        fs::write(crate::prefs::path(), "broken = [").unwrap();
        assert!(device.save(true).is_err());
        assert!(device.shown().is_err());
        assert!(device.decline().is_err());
        assert_eq!(fs::read_to_string(crate::prefs::path()).unwrap(), "broken = [");
        return;
    }
    let root = std::env::temp_dir().join(format!("digit-consent-{}", std::process::id()));
    fs::create_dir(&root).unwrap();
    let status = Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "device_support::declining_is_persistent_per_receiver_and_preserves_broken_preferences"])
        .env("DIGIT_CONSENT_TEST", "1").env("XDG_CONFIG_HOME", &root).status().unwrap();
    fs::remove_dir_all(root).unwrap();
    assert!(status.success());
}
