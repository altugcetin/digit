//! Compiled into both Digit and its one-shot rule installer. No external configuration.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Model {
    BarracudaChroma,
    BarracudaXMacronix,
    BarracudaXYsTech,
}

pub const MODELS: &[Model] = &[Model::BarracudaChroma, Model::BarracudaXMacronix, Model::BarracudaXYsTech];

impl Model {
    pub fn usb(self) -> (u16, u16) {
        match self {
            Self::BarracudaChroma => (0x1532, 0x0574),
            Self::BarracudaXYsTech => (0x1532, 0x0550),
            Self::BarracudaXMacronix => (0x1532, 0x0552),
        }
    }

    pub fn key(self) -> &'static str {
        match self {
            Self::BarracudaChroma => "barracuda-x-chroma",
            Self::BarracudaXYsTech => "barracuda-x-0550",
            Self::BarracudaXMacronix => "barracuda-x-0552",
        }
    }

    pub fn path(self) -> &'static str {
        match self {
            Self::BarracudaChroma => "/etc/udev/rules.d/70-digit-barracuda.rules",
            Self::BarracudaXYsTech => "/etc/udev/rules.d/70-digit-barracuda-x-0550.rules",
            Self::BarracudaXMacronix => "/etc/udev/rules.d/70-digit-barracuda-x-0552.rules",
        }
    }

    pub fn rule(self) -> &'static str {
        match self {
            Self::BarracudaChroma => include_str!("../../../data/udev/70-digit-barracuda.rules"),
            Self::BarracudaXYsTech => include_str!("../../../data/udev/70-digit-barracuda-x-0550.rules"),
            Self::BarracudaXMacronix => include_str!("../../../data/udev/70-digit-barracuda-x-0552.rules"),
        }
    }

    pub fn matches(self, info: &str) -> bool {
        let (v, p) = self.usb();
        let id = format!("HID_ID=0003:{v:08X}:{p:08X}");
        info.lines().any(|l| l == id)
    }
}

#[test]
fn only_verified_usb_receivers_match() {
    let model = Model::BarracudaChroma;
    assert!(model.matches("HID_ID=0003:00001532:00000574"));
    assert!(!model.matches("HID_ID=0003:00001532:00000552"));
    assert!(!model.matches("HID_ID=0005:00001532:00000574"));
}

#[test]
fn each_receiver_has_a_separate_rule_and_preference() {
    for &model in MODELS {
        let (vendor, product) = model.usb();
        let info = format!("HID_ID=0003:{vendor:08X}:{product:08X}");
        assert!(model.matches(&info));
        assert!(model.rule().contains(&format!("ATTRS{{idProduct}}==\"{product:04x}\"")));
        for &other in MODELS.iter().filter(|m| **m != model) {
            assert!(!other.matches(&info));
            assert_ne!(model.path(), other.path());
            assert_ne!(model.key(), other.key());
        }
    }
}
