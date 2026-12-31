//! The keyboard layouts in use, picked from the ones the system has.

use crate::{sorter::Sorter, ui};
use gtk::{glib, prelude::*};
use kit::xkb::{self, Id};
use std::rc::Rc;

/// On each row: its layout, and what says it's the default.
const ID: &str = "digit-layout";
const DEFAULT: &str = "digit-default";

struct Tile {
    pick: gtk::DropDown,
    rows: Sorter,
    /// The row that sets the keys to switch layouts with; one layout leaves nothing to switch.
    switch: glib::WeakRef<gtk::Box>,
}

/// A row that adds layouts from a searchable list, with the ones in use under it.
pub fn tile(switch: &gtk::Box) -> gtk::Box {
    let tile = ui::block();
    let all = xkb::known();
    let (row, end) = ui::row(Some("keyboard"), "Layouts", if all.is_empty() { "Couldn't read the system's layouts" } else { "Up to four. The first is the default" });
    let mut labels = vec!["Add a layout…"];
    labels.extend(all.iter().map(|l| l.name.as_str()));
    let pick = ui::dropdown(&labels, 0);
    pick.set_expression(Some(gtk::PropertyExpression::new(gtk::StringObject::static_type(), gtk::Expression::NONE, "string")));
    pick.set_enable_search(true);
    // "dvorak" finds "English (Dvorak)".
    pick.set_search_match_mode(gtk::StringFilterMatchMode::Substring);
    end.append(&pick);
    tile.append(&row);
    let shared = Rc::new_cyclic(|weak: &std::rc::Weak<Tile>| {
        let weak = weak.clone();
        let rows = Sorter::new(move || weak.upgrade().is_some_and(|tile| sorted(&tile)));
        Tile { pick: pick.clone(), rows, switch: switch.downgrade() }
    });
    tile.append(&shared.rows);
    fill(&shared);
    let weak = Rc::downgrade(&shared);
    pick.connect_selected_notify(move |p| {
        let Some(i) = p.selected().checked_sub(1) else { return };
        p.set_selected(0);
        let (Some(tile), Some(layout)) = (weak.upgrade(), all.get(i as usize)) else { return };
        change(&tile, |list| add(list, &layout.id));
    });
    // The rows' buttons only borrow it.
    kit::tag::set(&tile, "digit-layouts", shared);
    tile
}

/// Saves a change to the list and shows it once the click that made it is over (its button is
/// among the ones redrawn).
fn change(tile: &Rc<Tile>, edit: impl FnOnce(&mut Vec<Id>) -> Result<(), &'static str>) {
    let mut list = xkb::chosen(&crate::prefs::read());
    if let Err(e) = edit(&mut list) {
        ui::fail(e);
        return;
    }
    if !crate::desktop::save_many(&xkb::stored(&list)) { return; }
    let weak = Rc::downgrade(tile);
    glib::idle_add_local_once(move || if let Some(tile) = weak.upgrade() { fill(&tile); });
}

fn add(list: &mut Vec<Id>, id: &Id) -> Result<(), &'static str> {
    if list.contains(id) { return Err("That layout is already there"); }
    if list.len() >= xkb::MOST { return Err("Remove a layout to add another"); }
    list.push(id.clone());
    Ok(())
}

/// Puts `list` in the order of `order`; what isn't in it goes last.
fn sort(list: &mut [Id], order: &[Id]) {
    list.sort_by_key(|l| order.iter().position(|o| o == l).unwrap_or(usize::MAX));
}

/// Saves the order the rows were dragged into.
fn sorted(tile: &Tile) -> bool {
    let order: Vec<Id> = tile.rows.rows().iter().filter_map(|r| kit::tag::get(r, ID)).collect();
    let mut list = xkb::chosen(&crate::prefs::read());
    sort(&mut list, &order);
    let ok = crate::desktop::save_many(&xkb::stored(&list));
    if ok { mark(tile); }
    ok
}

/// Says "Default" on the first of several rows.
fn mark(tile: &Tile) {
    let rows = tile.rows.rows();
    for (i, row) in rows.iter().enumerate() {
        if let Some(label) = kit::tag::get::<gtk::Label>(row, DEFAULT) { label.set_visible(i == 0 && rows.len() > 1); }
    }
}

fn remove(list: &mut Vec<Id>, id: &Id) -> Result<(), &'static str> {
    if list.len() < 2 { return Err("Keep at least one layout"); }
    list.retain(|l| l != id);
    Ok(())
}

fn fill(tile: &Rc<Tile>) {
    let list = xkb::chosen(&crate::prefs::read());
    let several = list.len() > 1;
    let rows = list.iter().map(|id| {
        let known = xkb::known().iter().find(|l| l.id == *id);
        let code = if id.1.is_empty() { id.0.clone() } else { format!("{} ({})", id.0, id.1) };
        let (row, end) = ui::row(None, known.map_or(&code, |l| &l.name), if known.is_none() { "Not in the system's list" } else { "" });
        // Where the row above has its icon, so the names line up.
        let grip = ui::sym(if several { "drag_indicator" } else { "" });
        grip.add_css_class("glyph");
        grip.add_css_class("grip");
        grip.set_valign(gtk::Align::Center);
        row.prepend(&grip);
        let default = ui::text("Default", "sub");
        end.append(&default);
        if several {
            grip.set_cursor_from_name(Some("grab"));
            grip.set_tooltip_text(Some("Drag to reorder"));
            let b = kit::app::control("close", "on-hover");
            b.set_tooltip_text(Some("Remove"));
            let (weak, id) = (Rc::downgrade(tile), id.clone());
            b.connect_clicked(move |_| if let Some(tile) = weak.upgrade() { change(&tile, |list| remove(list, &id)); });
            end.append(&b);
        }
        kit::tag::set(&row, ID, id.clone());
        kit::tag::set(&row, DEFAULT, default);
        row
    }).collect();
    tile.rows.put(rows);
    mark(tile);
    tile.pick.set_sensitive(list.len() < xkb::MOST && !xkb::known().is_empty());
    tile.pick.set_tooltip_text((list.len() >= xkb::MOST).then_some("Remove a layout to add another"));
    if let Some(switch) = tile.switch.upgrade() { switch.set_visible(several); }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn layouts_are_added_once_up_to_four_and_the_last_one_stays() {
        let id = |layout: &str, variant: &str| -> Id { (layout.into(), variant.into()) };
        let mut list = vec![id("us", "")];
        assert!(remove(&mut list, &id("us", "")).is_err());
        assert!(add(&mut list, &id("us", "")).is_err());
        for l in [id("tr", ""), id("tr", "f"), id("de", "")] { add(&mut list, &l).unwrap(); }
        assert!(add(&mut list, &id("fr", "")).is_err());
        sort(&mut list, &[id("us", ""), id("tr", "f"), id("tr", "")]);
        assert_eq!(list, [id("us", ""), id("tr", "f"), id("tr", ""), id("de", "")]);
        remove(&mut list, &id("us", "")).unwrap();
        assert_eq!(list[0], id("tr", "f"));
    }
}
