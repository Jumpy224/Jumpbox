//! Tab groups and tab names.
//!
//! A group is a named, coloured run of neighbouring tabs that can be collapsed to a chip.
//! `App::tabs` stays one flat list; `normalise` restores the ordering rules after any
//! change: pinned tabs first, each group's tabs together, no empty groups.

use crate::{App, Tab};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

pub const COLORS: [&str; 6] = ["green", "cyan", "purple", "orange", "red", "yellow"];

#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
#[serde(default)]
pub struct TabGroup {
    pub id: u64,
    pub name: String,
    pub color: String,
    pub collapsed: bool,
}

impl TabGroup {
    pub fn label(&self) -> String {
        if self.name.is_empty() {
            format!("Unnamed group ({})", self.color)
        } else {
            self.name.clone()
        }
    }
}

/// New order (as old indices) for tabs given as (pinned, group).
fn ordered(tabs: &[(bool, Option<u64>)]) -> Vec<usize> {
    let mut out: Vec<usize> = (0..tabs.len()).filter(|&i| tabs[i].0).collect();
    let mut done = std::collections::HashSet::new();
    for (i, (pinned, group)) in tabs.iter().enumerate() {
        match group {
            _ if *pinned => {}
            None => out.push(i),
            // A group sits where its first tab is.
            Some(g) if done.insert(*g) => {
                out.extend((i..tabs.len()).filter(|&j| !tabs[j].0 && tabs[j].1 == Some(*g)));
            }
            Some(_) => {}
        }
    }
    out
}

/// Which group a tab dropped between `prev` and `next` ends up in.
fn group_after_move(own: Option<u64>, prev: Option<u64>, next: Option<u64>) -> Option<u64> {
    if prev.is_some() && prev == next {
        prev // dropped inside a group
    } else if own.is_some() && (own == prev || own == next) {
        own // still touching its own group
    } else {
        None
    }
}

fn clean(name: &str) -> String {
    name.trim().chars().filter(|c| !c.is_control()).take(80).collect()
}

impl App {
    pub fn group(&self, id: u64) -> Option<&TabGroup> {
        self.groups.iter().find(|g| g.id == id)
    }

    fn collapsed(&self, t: &Tab) -> bool {
        t.group.and_then(|g| self.group(g)).is_some_and(|g| g.collapsed)
    }

    /// Hidden from the tab strip: in a collapsed group and not the tab being shown.
    pub fn is_hidden(&self, i: usize) -> bool {
        i != self.active && self.collapsed(&self.tabs[i])
    }

    /// Tabs shown in the strip, for Ctrl+Tab and Ctrl+1…9.
    pub fn visible_tabs(&self) -> Vec<usize> {
        (0..self.tabs.len()).filter(|&i| !self.is_hidden(i)).collect()
    }

    pub fn groups_json(&self) -> Vec<Value> {
        self.groups
            .iter()
            .map(|g| {
                let count = self.tabs.iter().filter(|t| t.group == Some(g.id)).count();
                json!({"id": g.id, "name": g.name, "color": g.color, "collapsed": g.collapsed, "count": count})
            })
            .collect()
    }

    /// Restore the ordering rules, keeping the same tab active.
    pub fn normalise(&mut self) {
        for t in self.tabs.iter_mut() {
            if t.pinned || !t.group.is_some_and(|g| self.groups.iter().any(|x| x.id == g)) {
                t.group = None;
            }
        }
        self.groups.retain(|g| self.tabs.iter().any(|t| t.group == Some(g.id)));
        self.prune_sessions();
        let active = self.tabs.get(self.active).map(|t| t.id);
        let order = ordered(&self.tabs.iter().map(|t| (t.pinned, t.group)).collect::<Vec<_>>());
        if order.iter().enumerate().any(|(i, &o)| i != o) {
            let mut old: Vec<Option<Tab>> = std::mem::take(&mut self.tabs).into_iter().map(Some).collect();
            self.tabs = order.into_iter().filter_map(|i| old[i].take()).collect();
            self.active = active.and_then(|id| self.tab_idx(id)).unwrap_or(0);
        }
        self.tabs_changed();
    }

    fn tabs_changed(&mut self) {
        self.session_dirty = true;
        self.chrome_dirty = true;
        self.sidebar_dirty = true;
    }

    /// After dragging the tab now at `i`: join or leave a group depending on its neighbours.
    pub fn regroup_after_move(&mut self, i: usize) {
        if self.tabs[i].pinned {
            return;
        }
        let at = |j: Option<usize>| j.and_then(|j| self.tabs.get(j)).and_then(|t| t.group);
        self.tabs[i].group = group_after_move(self.tabs[i].group, at(i.checked_sub(1)), at(Some(i + 1)));
    }

    pub fn new_group(&mut self, tab: u64, name: &str) {
        let Some(i) = self.tab_idx(tab) else { return };
        let id = self.groups.iter().map(|g| g.id).max().unwrap_or(0) + 1;
        // Use a colour that isn't taken yet, if there is one.
        let color = COLORS
            .iter()
            .find(|c| !self.groups.iter().any(|g| g.color == **c))
            .unwrap_or(&COLORS[id as usize % COLORS.len()]);
        self.groups.push(TabGroup { id, name: clean(name), color: color.to_string(), collapsed: false });
        self.tabs[i].pinned = false;
        self.tabs[i].group = Some(id);
        self.normalise();
    }

    pub fn set_tab_group(&mut self, tab: u64, group: Option<u64>) {
        let Some(i) = self.tab_idx(tab) else { return };
        if self.tabs[i].group == group || group.is_some_and(|g| self.group(g).is_none()) {
            return;
        }
        let old = self.tabs[i].group;
        let active = self.tabs[self.active].id;
        let mut t = self.tabs.remove(i);
        t.pinned = false;
        t.group = group;
        // Joining: go to the end of that group. Leaving: go just after the old one.
        let to = group
            .or(old)
            .and_then(|g| self.tabs.iter().rposition(|x| x.group == Some(g)))
            .map_or(i, |p| p + 1)
            .min(self.tabs.len());
        self.tabs.insert(to, t);
        self.active = self.tab_idx(active).unwrap_or(0);
        self.normalise();
    }

    pub fn rename_tab(&mut self, tab: u64, name: &str) {
        if let Some(i) = self.tab_idx(tab) {
            self.tabs[i].name = clean(name);
            self.update_window_title();
            self.tabs_changed();
        }
    }

    pub fn edit_group(&mut self, id: u64, f: impl FnOnce(&mut TabGroup)) {
        if let Some(g) = self.groups.iter_mut().find(|g| g.id == id) {
            f(g);
            g.name = clean(&g.name);
            self.tabs_changed();
        }
    }

    pub fn toggle_group(&mut self, id: u64) {
        self.edit_group(id, |g| g.collapsed = !g.collapsed);
    }

    pub fn ungroup(&mut self, id: u64) {
        self.groups.retain(|g| g.id != id);
        self.normalise();
    }

    pub fn sleep_group(&mut self, id: u64) {
        for i in 0..self.tabs.len() {
            if self.tabs[i].group == Some(id) && !self.tabs[i].audible {
                self.sleep_tab(i);
            }
        }
        self.sidebar_dirty = true;
    }

    pub fn close_group(&mut self, id: u64) {
        // Move away first, so closing doesn't load each remaining tab in turn.
        if self.tabs[self.active].group == Some(id) {
            let near = |i: &usize| i.abs_diff(self.active);
            let other = (0..self.tabs.len())
                .filter(|&i| self.tabs[i].group != Some(id))
                .min_by_key(|i| (self.is_hidden(*i), near(i)));
            match other {
                Some(i) => self.activate(i),
                None => {
                    let end = self.tabs.len();
                    self.open_tab_at("", true, false, Some(end));
                }
            }
        }
        let ids: Vec<u64> = self.tabs.iter().filter(|t| t.group == Some(id)).map(|t| t.id).collect();
        for t in ids {
            self.close_tab_id(t);
        }
    }

    /// Actions on a group, from its menu or the command palette ("group:<action>:<id>").
    pub fn group_action(&mut self, action: &str, id: u64) {
        match action {
            "toggle" => self.toggle_group(id),
            "rename" => {
                let name = self.group(id).map(|g| g.name.clone()).unwrap_or_default();
                self.prompt(&format!("group_rename:{id}"), "Name this group", &name);
            }
            "new_tab" => {
                if let Some(last) = self.tabs.iter().rposition(|t| t.group == Some(id)) {
                    self.edit_group(id, |g| g.collapsed = false);
                    let i = self.open_tab_at("", true, false, Some(last + 1));
                    let tab = self.tabs[i].id;
                    self.set_tab_group(tab, Some(id));
                }
            }
            "sleep" => self.sleep_group(id),
            "ungroup" => self.ungroup(id),
            "close" => self.close_group(id),
            c if COLORS.contains(&c) => self.edit_group(id, |g| g.color = c.to_string()),
            _ => {}
        }
    }

    pub fn group_menu(&mut self, id: u64, x: f64, y: f64) {
        use muda::{CheckMenuItem, Menu, MenuItem, PredefinedMenuItem, Submenu};
        let Some(g) = self.group(id).cloned() else { return };
        let item = |action: &str, text: &str| MenuItem::with_id(format!("group:{action}:{id}"), text, true, None);
        let colors = Submenu::new("Colour", true);
        for c in COLORS {
            let label = c[..1].to_uppercase() + &c[1..];
            let _ = colors.append(&CheckMenuItem::with_id(format!("group:{c}:{id}"), label, true, g.color == c, None));
        }
        let menu = Menu::new();
        let _ = menu.append_items(&[
            &item("toggle", if g.collapsed { "Expand" } else { "Collapse" }),
            &item("rename", "Rename…"),
            &colors,
            &PredefinedMenuItem::separator(),
            &item("new_tab", "New tab in group"),
            &item("sleep", "Sleep group (free its memory)"),
            &PredefinedMenuItem::separator(),
            &item("ungroup", "Ungroup (keep tabs)"),
            &item("close", "Close group"),
        ]);
        self.popup(menu, x, y);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn groups_stay_together_and_pinned_first() {
        let (a, b) = (Some(1), Some(2));
        assert_eq!(ordered(&[(false, a), (false, None), (false, a), (true, None), (false, b)]), [3, 0, 2, 1, 4]);
        assert_eq!(ordered(&[(false, None), (false, a), (false, a)]), [0, 1, 2]);
        assert_eq!(ordered(&[]), Vec::<usize>::new());
    }

    #[test]
    fn dragging_joins_and_leaves_groups() {
        let (a, b) = (Some(1), Some(2));
        assert_eq!(group_after_move(None, a, a), a); // into the middle of a group
        assert_eq!(group_after_move(a, None, a), a); // to its own group's edge
        assert_eq!(group_after_move(a, None, None), None); // out of the group
        assert_eq!(group_after_move(None, a, b), None); // between two groups
        assert_eq!(group_after_move(b, a, a), a);
    }
}
