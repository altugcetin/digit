pub use kit::style::*;

/// The apps' style, and over it what Settings draws the way the shell's panels do: Control
/// Center's tiles and round buttons, and the notch's tabs.
pub fn css() -> String {
    let i = ink();
    let (main, meta, accent) = (&i.main, &i.meta, &i.accent);
    let orb = format!("mix(@d_base, {main}, 0.10)");
    let base = kit::style::css();
    format!(
        r#"{base}
/* The sidebar: tabs, as the notch's. */
.side row {{ border-radius: var(--r-ctl); padding: 7px 14px; font-weight: 520; }}
.side row .name {{ font-size: 14px; }}
.side row .sym {{ font-size: 19px; }}
.side row:selected {{ background: alpha({main}, 0.15); }}
.side row:selected .sym {{ font-variation-settings: "FILL" 1; }}
.side row.group, .side row.group:hover {{ font-size: 14px; color: {main}; padding: 16px 14px 6px 14px; }}
.side row.group.first {{ padding-top: 4px; }}
entry.side-search {{ border-radius: var(--r-ctl); background: @d_card; padding: 7px 14px; }}
.heading {{ font-size: 14px; color: {main}; margin: 20px 4px 10px 4px; }}
.heading.inset {{ margin: 12px 16px 2px 16px; }}
.controls {{ margin: 16px 16px 0 0; }}
.controls .session-warning {{ background: {yellow}; color: #211b06; min-width: 20px; min-height: 20px; border-radius: 999px; font-size: 14px; font-weight: 800; }}
.session-hint {{ background: @d_pop; color: {main}; border-radius: var(--r-ctl); padding: 8px 12px; font-size: 12px; box-shadow: 0 2px 8px alpha(black, 0.2), 0 0 0 1px alpha({main}, 0.08); }}
.controls button.ctl {{ background: {orb}; color: {main}; min-width: 34px; min-height: 34px; }}
.controls button.ctl:hover {{ background: mix(@d_base, {main}, 0.17); }}
.controls button.ctl.close:hover {{ background: mix(@d_base, {risk}, 0.30); color: {risk}; }}

/* Tiles. */
.page-bar .title {{ margin: 22px 0 8px 32px; }}
.page {{ padding-top: 0; }}
.title + .deck {{ margin-top: 12px; }}
.page > .deck:first-child {{ margin-top: 8px; }}
.glyph {{ font-size: 22px; min-width: 24px; }}
.deck > .row, .deck > .block {{ background: @d_card; border-radius: var(--r-pop); transition: background-color 220ms cubic-bezier(0.2, 0, 0, 1), transform 260ms cubic-bezier(0.05, 0.7, 0.1, 1), opacity 220ms ease; }}
.deck > .row {{ padding: calc(var(--row-y) - 1px) 16px; min-height: 44px; }}
.deck > .block {{ padding: 4px 2px; }}
.deck .name, .card .name {{ font-size: 14px; font-weight: 560; }}
.deck .sub, .card .sub {{ font-size: 12.5px; font-weight: 420; }}
.deck > .row label, .deck > .row .sym {{ transition: color 220ms cubic-bezier(0.2, 0, 0, 1); }}
.deck > .row.toggle:hover, .deck > .row.pick:hover {{ background: mix(@d_card, {main}, 0.05); }}
/* Not one that opens a list: the list would take its place from the shrunk row. */
.deck > .row.toggle:active {{ transform: scale(0.99); }}
/* Nothing to do for now: dim, as the notch's buttons are then. */
.deck > .row:disabled, .deck > .block:disabled {{ opacity: 0.45; }}
.deck > .row:disabled digit-switch, .deck > .block:disabled digit-switch, .deck > .row:disabled label, .deck > .row:disabled image, .deck > .row:disabled entry, .deck > .row:disabled scale, .deck > .row:disabled dropdown, .deck > .row:disabled button:not(.on-hover), .deck > .block:disabled label, .deck > .block:disabled image, .deck > .block:disabled entry, .deck > .block:disabled scale, .deck > .block:disabled dropdown, .deck > .block:disabled button:not(.on-hover) {{ filter: none; opacity: 1; }}
.deck > .row.controlled {{ background: @d_card; }}
.deck > .row.controlled .name, .deck > .row.controlled .sym {{ color: {main}; }}
.deck > .row.controlled .sub {{ color: {meta}; }}
.deck > .row.found, .deck > .block > .row.found, digit-sorter > .row.found {{ background: mix(@d_card, {accent}, 0.25); }}
.row.nested {{ padding-left: 16px; }}
/* Rows that are dragged into order; the one that's held is lifted off the tile. */
digit-sorter > .row {{ background: @d_card; transition: background-color 160ms cubic-bezier(0.2, 0, 0, 1); }}
digit-sorter > .row.held {{ background: mix(@d_card, {main}, 0.10); }}
digit-sorter .grip {{ color: alpha({main}, 0.35); font-size: 18px; }}

/* Controls in them. */
.pick dropdown.picker > button, .pick dropdown.picker > button:hover, .pick dropdown.picker > button:checked {{ background: transparent; box-shadow: none; padding: 0; min-height: 20px; color: {meta}; font-size: 13.5px; font-weight: 450; }}
.pick dropdown.picker > button .pick-chevron, .pick .arrow {{ font-size: 18px; color: {meta}; margin-left: 4px; }}
.pick popover.menu-pop {{ padding: 0; }}
.pick popover.menu-pop > contents {{ min-width: 180px; }}
.deck .seg, .card .seg {{ background: transparent; box-shadow: none; padding: 0; }}
.deck .seg > button, .card .seg > button {{ border-radius: var(--r-ctl); padding: 4px 14px; min-height: 24px; }}
.deck .seg > button:hover, .card .seg > button:hover {{ background: alpha({main}, 0.06); }}
.deck .seg > button:checked, .card .seg > button:checked {{ background: alpha({main}, 0.15); box-shadow: none; }}
.deck scale trough, .card scale trough {{ min-height: 6px; border-radius: 3px; background: alpha({main}, 0.15); }}
.deck scale highlight, .card scale highlight {{ min-height: 6px; border-radius: 3px; }}
.deck scale slider, .card scale slider {{ background: {accent}; min-width: 14px; min-height: 14px; margin: -4px; transition: min-width 160ms ease, min-height 160ms ease, margin 160ms ease; }}
.deck scale:hover slider, .card scale:hover slider {{ min-width: 18px; min-height: 18px; margin: -6px; }}
.deck entry, .card entry {{ background: alpha({main}, 0.07); color: {main}; border: none; box-shadow: none; border-radius: var(--r-ctl); padding: 5px 14px; min-height: 24px; }}
"#,
        yellow = kit::palette::YELLOW.rgba(),
        risk = i.risk
    )
}
