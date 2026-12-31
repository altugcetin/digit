//! Keyboard layouts: the ones the system knows by name, and the ones picked in Settings.

use std::path::PathBuf;
use std::sync::LazyLock;

/// A keymap has room for this many layouts; XKB drops the rest.
pub const MOST: usize = 4;

/// A layout and its variant, as XKB names them; the plain layout has no variant.
pub type Id = (String, String);

pub struct Layout {
    pub id: Id,
    pub name: String,
}

/// Every layout and variant there is, by name.
pub fn known() -> &'static [Layout] {
    static KNOWN: LazyLock<Vec<Layout>> = LazyLock::new(|| {
        let lists = folders().into_iter().filter_map(|f| std::fs::read_to_string(f.join("rules/evdev.xml")).ok());
        gather(lists)
    });
    &KNOWN
}

/// Where XKB looks, the user's own layouts first.
fn folders() -> Vec<PathBuf> {
    let env = |key: &str| std::env::var_os(key).map(PathBuf::from);
    let home = gtk::glib::home_dir();
    let mut all = vec![
        env("XDG_CONFIG_HOME").filter(|p| p.is_absolute()).unwrap_or_else(|| home.join(".config")).join("xkb"),
        home.join(".xkb"),
        env("XKB_CONFIG_EXTRA_PATH").unwrap_or_else(|| "/etc/xkb".into()),
    ];
    let system = ["/usr/share/xkeyboard-config-2", "/usr/share/X11/xkb"].into_iter().map(PathBuf::from);
    all.extend(env("XKB_CONFIG_ROOT").into_iter().chain(system).find(|p| p.join("rules/evdev.xml").is_file()));
    all
}

fn gather(lists: impl Iterator<Item = String>) -> Vec<Layout> {
    let mut seen = std::collections::HashSet::new();
    let mut all: Vec<Layout> = lists.flat_map(|text| parse(&text)).filter(|l| seen.insert(l.id.clone())).collect();
    all.sort_by_cached_key(|l| l.name.to_lowercase());
    all
}

fn parse(text: &str) -> Vec<Layout> {
    let options = roxmltree::ParsingOptions { allow_dtd: true, ..Default::default() };
    let Ok(doc) = roxmltree::Document::parse_with_options(text, options) else { return Vec::new() };
    let said = |node: roxmltree::Node, tag: &str| {
        let config = node.children().find(|n| n.has_tag_name("configItem"))?;
        let text = config.children().find(|n| n.has_tag_name(tag))?.text()?.trim();
        (!text.is_empty()).then(|| text.to_string())
    };
    let mut all = Vec::new();
    for layout in doc.descendants().filter(|n| n.has_tag_name("layout")) {
        let Some(code) = said(layout, "name") else { continue };
        if let Some(name) = said(layout, "description") {
            all.push(Layout { id: (code.clone(), String::new()), name });
        }
        for variant in layout.descendants().filter(|n| n.has_tag_name("variant")) {
            if let (Some(v), Some(name)) = (said(variant, "name"), said(variant, "description")) {
                all.push(Layout { id: (code.clone(), v), name });
            }
        }
    }
    all
}

/// The layouts in use, the default first.
pub fn chosen(t: &toml::Table) -> Vec<Id> {
    let (layouts, variants) = (crate::prefs::text(t, "hypr_kb_layout", "us"), crate::prefs::text(t, "hypr_kb_variant", ""));
    let mut variants = variants.split(',').map(str::trim);
    let mut list: Vec<Id> = Vec::new();
    for layout in layouts.split(',').map(str::trim) {
        let id = (layout.to_string(), variants.next().unwrap_or("").to_string());
        if !layout.is_empty() && !list.contains(&id) { list.push(id); }
    }
    if list.is_empty() { vec![("us".into(), String::new())] } else { list }
}

/// The names of the layouts in use that the system knows.
pub fn names() -> Vec<String> {
    let used = chosen(&crate::prefs::read());
    known().iter().filter(|l| used.contains(&l.id)).map(|l| l.name.clone()).collect()
}

/// `list` as the settings that hold it: the layouts, and a variant for each.
pub fn stored(list: &[Id]) -> [(&'static str, toml::Value); 2] {
    let (layouts, variants) = joined(list);
    [("hypr_kb_layout", toml::Value::String(layouts)), ("hypr_kb_variant", toml::Value::String(variants))]
}

/// `list` as compositors take it: the layouts, and as many variants or none at all.
pub fn joined(list: &[Id]) -> (String, String) {
    let layouts = list.iter().map(|l| l.0.as_str()).collect::<Vec<_>>().join(",");
    let variants = if list.iter().all(|l| l.1.is_empty()) { String::new() } else { list.iter().map(|l| l.1.as_str()).collect::<Vec<_>>().join(",") };
    (layouts, variants)
}

/// The keys that switch layouts. With one layout they'd do nothing but take the keys away.
pub fn switch(t: &toml::Table) -> Option<&'static str> {
    if chosen(t).len() < 2 { return None; }
    match crate::prefs::text(t, "hypr_layout_switch", "none").as_str() {
        "alt_shift" => Some("grp:alt_shift_toggle"),
        "ctrl_shift" => Some("grp:ctrl_shift_toggle"),
        "win_space" => Some("grp:win_space_toggle"),
        "caps" => Some("grp:caps_toggle"),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn id(layout: &str, variant: &str) -> Id { (layout.into(), variant.into()) }

    #[test]
    fn layouts_and_variants_are_listed_by_name_and_the_users_own_come_first() {
        let item = |name: &str, said: &str| format!("<configItem><name>{name}</name><description>{said}</description></configItem>");
        let system = format!("<!DOCTYPE xkbConfigRegistry SYSTEM \"xkb.dtd\"><xkbConfigRegistry><modelList><model>{}</model></modelList><layoutList><layout>{}<variantList><variant>{}</variant></variantList></layout><layout>{}<variantList/></layout></layoutList></xkbConfigRegistry>", item("pc105", "Generic"), item("tr", "Turkish"), item("f", "Turkish (F)"), item("al", "Albanian"));
        let own = format!("<xkbConfigRegistry><layoutList><layout><configItem><name>tr</name></configItem><variantList><variant>{}</variant><variant>{}</variant></variantList></layout></layoutList></xkbConfigRegistry>", item("f", "My F"), item("mine", "Mine"));
        let all = gather([own, "broken <".into(), system].into_iter());
        let all: Vec<_> = all.iter().map(|l| (l.name.as_str(), l.id.0.as_str(), l.id.1.as_str())).collect();
        assert_eq!(all, [("Albanian", "al", ""), ("Mine", "tr", "mine"), ("My F", "tr", "f"), ("Turkish", "tr", "")]);
    }

    #[test]
    fn each_layout_keeps_its_own_variant() {
        let of = |s: &str| chosen(&s.parse().unwrap());
        assert_eq!(of(""), [id("us", "")]);
        assert_eq!(of("hypr_kb_layout = ' , '"), [id("us", "")]);
        assert_eq!(of("hypr_kb_layout = 'us, tr'"), [id("us", ""), id("tr", "")]);
        assert_eq!(of("hypr_kb_layout = 'us,us'"), [id("us", "")]);
        assert_eq!(of("hypr_kb_layout = 'us,tr'\nhypr_kb_variant = ',f'"), [id("us", ""), id("tr", "f")]);
        assert_eq!(of("hypr_kb_layout = 'us,,tr'\nhypr_kb_variant = 'intl,x,f'"), [id("us", "intl"), id("tr", "f")]);
        for list in [vec![id("us", ""), id("tr", "")], vec![id("tr", "f"), id("us", ""), id("own", "x")]] {
            let t: toml::Table = stored(&list).into_iter().map(|(k, v)| (k.to_string(), v)).collect();
            assert_eq!(chosen(&t), list);
        }
        assert_eq!(stored(&[id("us", ""), id("tr", "")])[1].1.as_str(), Some(""));
    }

    #[test]
    fn one_layout_leaves_the_switch_keys_alone() {
        let of = |s: &str| switch(&s.parse().unwrap());
        assert_eq!(of("hypr_layout_switch = 'caps'"), None);
        assert_eq!(of("hypr_kb_layout = 'us,tr'\nhypr_layout_switch = 'caps'"), Some("grp:caps_toggle"));
        assert_eq!(of("hypr_kb_layout = 'us,tr'"), None);
    }
}
