//! Customizable screenshot toolbar layout: tool order, custom groups/dividers,
//! overflow items, and More button visibility/position.

use serde::{Deserialize, Serialize};

use crate::{AnnotationConfig, AnnotationTool};

/// Every configurable tool or action on the screenshot toolbar.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ToolbarItem {
    Rect,
    Arrow,
    Line,
    Pen,
    Mosaic,
    Text,
    Step,
    Spotlight,
    Loupe,
    Undo,
    Clear,
    Scroll,
    RecordAnimation,
    RecordVideo,
    Edit,
    Ocr,
    Pin,
    Save,
    Cancel,
    Copy,
}

impl ToolbarItem {
    pub const ALL: [Self; 20] = [
        Self::Rect,
        Self::Arrow,
        Self::Line,
        Self::Pen,
        Self::Mosaic,
        Self::Text,
        Self::Step,
        Self::Spotlight,
        Self::Loupe,
        Self::Undo,
        Self::Clear,
        Self::Scroll,
        Self::RecordAnimation,
        Self::RecordVideo,
        Self::Edit,
        Self::Ocr,
        Self::Pin,
        Self::Save,
        Self::Cancel,
        Self::Copy,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Rect => "rect",
            Self::Arrow => "arrow",
            Self::Line => "line",
            Self::Pen => "pen",
            Self::Mosaic => "mosaic",
            Self::Text => "text",
            Self::Step => "step",
            Self::Spotlight => "spotlight",
            Self::Loupe => "loupe",
            Self::Undo => "undo",
            Self::Clear => "clear",
            Self::Scroll => "scroll",
            Self::RecordAnimation => "record_animation",
            Self::RecordVideo => "record_video",
            Self::Edit => "edit",
            Self::Ocr => "ocr",
            Self::Pin => "pin",
            Self::Save => "save",
            Self::Cancel => "cancel",
            Self::Copy => "copy",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        match value.trim().to_ascii_lowercase().as_str() {
            "rect" => Some(Self::Rect),
            "arrow" => Some(Self::Arrow),
            "line" => Some(Self::Line),
            "pen" => Some(Self::Pen),
            "mosaic" => Some(Self::Mosaic),
            "text" => Some(Self::Text),
            "step" => Some(Self::Step),
            "spotlight" => Some(Self::Spotlight),
            "loupe" => Some(Self::Loupe),
            "undo" => Some(Self::Undo),
            "clear" => Some(Self::Clear),
            "scroll" => Some(Self::Scroll),
            "record_animation" => Some(Self::RecordAnimation),
            "record_video" => Some(Self::RecordVideo),
            "edit" => Some(Self::Edit),
            "ocr" => Some(Self::Ocr),
            "pin" => Some(Self::Pin),
            "save" => Some(Self::Save),
            "cancel" => Some(Self::Cancel),
            "copy" => Some(Self::Copy),
            _ => None,
        }
    }

    pub fn as_annotation_tool(self) -> Option<AnnotationTool> {
        match self {
            Self::Rect => Some(AnnotationTool::Rect),
            Self::Arrow => Some(AnnotationTool::Arrow),
            Self::Line => Some(AnnotationTool::Line),
            Self::Pen => Some(AnnotationTool::Pen),
            Self::Mosaic => Some(AnnotationTool::Mosaic),
            Self::Text => Some(AnnotationTool::Text),
            Self::Step => Some(AnnotationTool::Step),
            Self::Spotlight => Some(AnnotationTool::Spotlight),
            Self::Loupe => Some(AnnotationTool::Loupe),
            _ => None,
        }
    }

    /// Annotation tools plus undo/clear are omitted during multi-region captures.
    pub fn is_annotation_related(self) -> bool {
        self.as_annotation_tool().is_some() || matches!(self, Self::Undo | Self::Clear)
    }
}

/// One slot in the screenshot toolbar layout: a tool, a custom group divider,
/// or the "More" overflow button.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ToolbarSlot {
    Item(ToolbarItem),
    Divider,
    More,
}

impl ToolbarSlot {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Item(item) => item.as_str(),
            Self::Divider => "divider",
            Self::More => "more",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        match value.trim().to_ascii_lowercase().as_str() {
            "divider" => Some(Self::Divider),
            "more" => Some(Self::More),
            other => ToolbarItem::parse(other).map(Self::Item),
        }
    }
}

impl Serialize for ToolbarSlot {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(self.as_str())
    }
}

impl<'de> Deserialize<'de> for ToolbarSlot {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let value = String::deserialize(deserializer)?;
        Self::parse(&value)
            .ok_or_else(|| serde::de::Error::custom(format!("unknown toolbar slot: {value}")))
    }
}

fn default_true() -> bool {
    true
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ToolbarConfig {
    #[serde(
        default = "default_toolbar_slots",
        deserialize_with = "deserialize_toolbar_slots"
    )]
    pub slots: Vec<ToolbarSlot>,
    #[serde(default, deserialize_with = "deserialize_toolbar_overflow")]
    pub hidden: Vec<ToolbarItem>,
    #[serde(default = "default_true")]
    pub show_more: bool,
}

impl Default for ToolbarConfig {
    fn default() -> Self {
        Self {
            slots: default_toolbar_slots(),
            hidden: Vec::new(),
            show_more: true,
        }
    }
}

impl ToolbarConfig {
    pub fn sanitize(&mut self) {
        let mut hidden = Vec::new();
        for item in std::mem::take(&mut self.hidden) {
            if !hidden.contains(&item) {
                hidden.push(item);
            }
        }
        let mut slots = Vec::with_capacity(self.slots.len() + 4);
        let mut seen_items = Vec::with_capacity(ToolbarItem::ALL.len());
        let mut seen_more = false;
        for slot in std::mem::take(&mut self.slots) {
            match slot {
                ToolbarSlot::Item(item) => {
                    if !hidden.contains(&item) && !seen_items.contains(&item) {
                        seen_items.push(item);
                        slots.push(ToolbarSlot::Item(item));
                    }
                }
                ToolbarSlot::Divider => {
                    if !slots.is_empty() && !matches!(slots.last(), Some(ToolbarSlot::Divider)) {
                        slots.push(ToolbarSlot::Divider);
                    }
                }
                ToolbarSlot::More => {
                    if !seen_more {
                        seen_more = true;
                        slots.push(ToolbarSlot::More);
                    }
                }
            }
        }
        for item in ToolbarItem::ALL {
            if !seen_items.contains(&item) && !hidden.contains(&item) {
                seen_items.push(item);
                if item.as_annotation_tool().is_some() {
                    let insert_at = slots
                        .iter()
                        .rposition(|slot| {
                            matches!(slot, ToolbarSlot::Item(existing) if existing.as_annotation_tool().is_some())
                        })
                        .map(|ix| ix + 1)
                        .or_else(|| {
                            slots
                                .iter()
                                .position(|slot| matches!(slot, ToolbarSlot::More))
                        })
                        .unwrap_or(slots.len());
                    slots.insert(insert_at, ToolbarSlot::Item(item));
                } else {
                    slots.push(ToolbarSlot::Item(item));
                }
            }
        }
        if seen_items.is_empty()
            && let Some(first) = hidden.first().copied()
        {
            hidden.remove(0);
            slots.insert(0, ToolbarSlot::Item(first));
        }
        while matches!(slots.last(), Some(ToolbarSlot::Divider)) {
            slots.pop();
        }
        if !seen_more {
            let insert_at = slots
                .iter()
                .position(|slot| matches!(slot, ToolbarSlot::Divider))
                .unwrap_or(slots.len());
            slots.insert(insert_at, ToolbarSlot::More);
        }
        self.slots = slots;
        self.hidden = hidden;
    }

    pub fn is_default(&self) -> bool {
        *self == Self::default()
    }

    pub fn reset(&mut self) {
        *self = Self::default();
    }

    pub fn move_slot(&mut self, index: usize, delta: isize) -> Option<usize> {
        let target = index as isize + delta;
        if index >= self.slots.len() || target < 0 || target >= self.slots.len() as isize {
            return None;
        }
        let target = target as usize;
        self.slots.swap(index, target);
        self.cleanup_dividers_preserving_slot(target)
    }

    fn cleanup_dividers_preserving_slot(&mut self, tracked: usize) -> Option<usize> {
        let mut tracked_index = tracked;
        let mut cleaned = Vec::with_capacity(self.slots.len());
        for (ix, &slot) in self.slots.iter().enumerate() {
            if matches!(slot, ToolbarSlot::Divider)
                && (cleaned.is_empty() || matches!(cleaned.last(), Some(ToolbarSlot::Divider)))
            {
                if ix == tracked_index {
                    tracked_index = cleaned.len().saturating_sub(1);
                } else if ix < tracked_index {
                    tracked_index = tracked_index.saturating_sub(1);
                }
                continue;
            }
            if ix == tracked_index {
                tracked_index = cleaned.len();
            }
            cleaned.push(slot);
        }
        while matches!(cleaned.last(), Some(ToolbarSlot::Divider)) {
            cleaned.pop();
            if tracked_index >= cleaned.len() {
                tracked_index = cleaned.len().saturating_sub(1);
            }
        }
        self.slots = cleaned;
        (!self.slots.is_empty()).then_some(tracked_index.min(self.slots.len() - 1))
    }

    pub fn visible_item_count(&self) -> usize {
        self.slots
            .iter()
            .filter(|slot| matches!(slot, ToolbarSlot::Item(_)))
            .count()
    }

    pub fn hide_item_at(&mut self, index: usize) -> bool {
        let Some(ToolbarSlot::Item(item)) = self.slots.get(index).copied() else {
            return false;
        };
        if self.visible_item_count() <= 1 {
            return false;
        }
        self.slots.remove(index);
        if !self.hidden.contains(&item) {
            self.hidden.push(item);
        }
        self.sanitize();
        true
    }

    pub fn show_item(&mut self, item: ToolbarItem) -> Option<usize> {
        let pos = self.hidden.iter().position(|candidate| *candidate == item)?;
        self.hidden.remove(pos);
        let insert_at = self
            .slots
            .iter()
            .position(|slot| matches!(slot, ToolbarSlot::More))
            .unwrap_or(self.slots.len());
        self.slots.insert(insert_at, ToolbarSlot::Item(item));
        self.sanitize();
        self.slots
            .iter()
            .position(|slot| *slot == ToolbarSlot::Item(item))
    }

    pub fn insert_divider_after(&mut self, index: usize) -> Option<usize> {
        if index >= self.slots.len() {
            return None;
        }
        if matches!(self.slots[index], ToolbarSlot::Divider)
            || index + 1 >= self.slots.len()
            || matches!(self.slots.get(index + 1), Some(ToolbarSlot::Divider))
        {
            return None;
        }
        let at = index + 1;
        self.slots.insert(at, ToolbarSlot::Divider);
        Some(at)
    }

    pub fn remove_divider_at(&mut self, index: usize) -> bool {
        if !matches!(self.slots.get(index), Some(ToolbarSlot::Divider)) {
            return false;
        }
        self.slots.remove(index);
        true
    }

    pub fn set_show_more(&mut self, show: bool) {
        self.show_more = show;
    }

    /// Move `slots[from]` so it sits immediately before `insert_before` in the
    /// pre-removal coordinate space. `sanitize` cleans up any invalid dividers.
    pub fn move_slot_to(&mut self, from: usize, insert_before: usize) -> bool {
        if from >= self.slots.len() {
            return false;
        }
        let before = self.slots.clone();
        let slot = self.slots.remove(from);
        let dest = if from < insert_before {
            insert_before.saturating_sub(1)
        } else {
            insert_before
        }
        .min(self.slots.len());
        self.slots.insert(dest, slot);
        self.sanitize();
        self.slots != before
    }

    /// Restore `item` from `hidden` into `slots` right before `insert_before`.
    pub fn show_item_at(&mut self, item: ToolbarItem, insert_before: usize) -> bool {
        let Some(pos) = self.hidden.iter().position(|candidate| *candidate == item) else {
            return false;
        };
        self.hidden.remove(pos);
        let dest = insert_before.min(self.slots.len());
        self.slots.insert(dest, ToolbarSlot::Item(item));
        self.sanitize();
        true
    }

    /// Enable the More button and place it immediately before `insert_before`.
    pub fn show_more_at(&mut self, insert_before: usize) -> bool {
        let before_slots = self.slots.clone();
        let before_show = self.show_more;
        let mut dest = insert_before.min(self.slots.len());
        if let Some(old_ix) = self
            .slots
            .iter()
            .position(|slot| matches!(slot, ToolbarSlot::More))
        {
            self.slots.remove(old_ix);
            if old_ix < dest {
                dest = dest.saturating_sub(1);
            }
        }
        let dest = dest.min(self.slots.len());
        self.slots.insert(dest, ToolbarSlot::More);
        self.show_more = true;
        self.sanitize();
        self.show_more != before_show || self.slots != before_slots
    }

    /// Insert a divider right before `insert_before`; `sanitize` rejects
    /// leading, trailing, or duplicate consecutive dividers.
    pub fn insert_divider_at(&mut self, insert_before: usize) -> bool {
        let before = self.slots.clone();
        let dest = insert_before.min(self.slots.len());
        self.slots.insert(dest, ToolbarSlot::Divider);
        self.sanitize();
        self.slots != before
    }

    /// Hide `slots[index]` into `hidden`, optionally at a specific `pool_pos`.
    pub fn hide_item_at_pool_pos(&mut self, index: usize, pool_pos: Option<usize>) -> bool {
        let Some(ToolbarSlot::Item(item)) = self.slots.get(index).copied() else {
            return false;
        };
        if self.visible_item_count() <= 1 {
            return false;
        }
        self.slots.remove(index);
        if !self.hidden.contains(&item) {
            let dest = pool_pos.unwrap_or(self.hidden.len()).min(self.hidden.len());
            self.hidden.insert(dest, item);
        }
        self.sanitize();
        true
    }

    /// Reorder a hidden item inside `hidden` right before `insert_before` in
    /// the pre-removal coordinate space.
    pub fn move_hidden_item(&mut self, item: ToolbarItem, insert_before: usize) -> bool {
        let Some(from) = self.hidden.iter().position(|candidate| *candidate == item) else {
            return false;
        };
        let before = self.hidden.clone();
        self.hidden.remove(from);
        let dest = if from < insert_before {
            insert_before.saturating_sub(1)
        } else {
            insert_before
        }
        .min(self.hidden.len());
        self.hidden.insert(dest, item);
        self.hidden != before
    }

    /// Projects annotation tool ordering and visibility onto `AnnotationConfig`
    /// so scroll-capture and image-editor toolbars stay consistent.
    pub fn sync_annotation_toolbar(&self, annotations: &mut AnnotationConfig) {
        let mut order = Vec::with_capacity(AnnotationTool::ALL.len());
        for slot in &self.slots {
            if let ToolbarSlot::Item(item) = slot
                && let Some(tool) = item.as_annotation_tool()
                && !order.contains(&tool)
            {
                order.push(tool);
            }
        }
        let mut hidden = Vec::new();
        for &item in &self.hidden {
            if let Some(tool) = item.as_annotation_tool() {
                if !order.contains(&tool) {
                    order.push(tool);
                }
                if !hidden.contains(&tool) {
                    hidden.push(tool);
                }
            }
        }
        annotations.toolbar_order = order;
        annotations.toolbar_hidden = hidden;
        annotations.sanitize();
    }
}

fn default_toolbar_slots() -> Vec<ToolbarSlot> {
    vec![
        ToolbarSlot::Item(ToolbarItem::Rect),
        ToolbarSlot::Item(ToolbarItem::Arrow),
        ToolbarSlot::Item(ToolbarItem::Line),
        ToolbarSlot::Item(ToolbarItem::Pen),
        ToolbarSlot::Item(ToolbarItem::Mosaic),
        ToolbarSlot::Item(ToolbarItem::Text),
        ToolbarSlot::Item(ToolbarItem::Step),
        ToolbarSlot::Item(ToolbarItem::Spotlight),
        ToolbarSlot::Item(ToolbarItem::Loupe),
        ToolbarSlot::More,
        ToolbarSlot::Divider,
        ToolbarSlot::Item(ToolbarItem::Undo),
        ToolbarSlot::Item(ToolbarItem::Clear),
        ToolbarSlot::Divider,
        ToolbarSlot::Item(ToolbarItem::Scroll),
        ToolbarSlot::Item(ToolbarItem::RecordAnimation),
        ToolbarSlot::Item(ToolbarItem::RecordVideo),
        ToolbarSlot::Item(ToolbarItem::Edit),
        ToolbarSlot::Divider,
        ToolbarSlot::Item(ToolbarItem::Ocr),
        ToolbarSlot::Item(ToolbarItem::Pin),
        ToolbarSlot::Item(ToolbarItem::Save),
        ToolbarSlot::Item(ToolbarItem::Cancel),
        ToolbarSlot::Item(ToolbarItem::Copy),
    ]
}

fn deserialize_toolbar_slots<'de, D>(deserializer: D) -> Result<Vec<ToolbarSlot>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let raw = Vec::<String>::deserialize(deserializer).unwrap_or_default();
    if raw.is_empty() {
        return Ok(default_toolbar_slots());
    }
    Ok(raw
        .iter()
        .filter_map(|value| ToolbarSlot::parse(value))
        .collect())
}

fn deserialize_toolbar_overflow<'de, D>(deserializer: D) -> Result<Vec<ToolbarItem>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let raw = Vec::<String>::deserialize(deserializer).unwrap_or_default();
    Ok(raw
        .iter()
        .filter_map(|value| ToolbarItem::parse(value))
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Config;

    #[test]
    fn toolbar_config_supports_custom_groups_more_position_visibility_and_roundtrip() {
        let mut config = Config::default();
        assert!(config.capture.toolbar.is_default());

        let copy_ix = config
            .capture
            .toolbar
            .slots
            .iter()
            .position(|slot| *slot == ToolbarSlot::Item(ToolbarItem::Copy))
            .unwrap();
        let new_ix = config.capture.toolbar.move_slot(copy_ix, -1).unwrap();
        assert_eq!(new_ix, copy_ix - 1);

        let div_ix = config.capture.toolbar.insert_divider_after(0).unwrap();
        assert_eq!(config.capture.toolbar.slots[div_ix], ToolbarSlot::Divider);
        assert!(config.capture.toolbar.insert_divider_after(0).is_none());
        assert!(config.capture.toolbar.remove_divider_at(div_ix));

        let scroll_ix = config
            .capture
            .toolbar
            .slots
            .iter()
            .position(|slot| *slot == ToolbarSlot::Item(ToolbarItem::Scroll))
            .unwrap();
        assert!(config.capture.toolbar.hide_item_at(scroll_ix));
        assert!(config.capture.toolbar.hidden.contains(&ToolbarItem::Scroll));

        config.capture.toolbar.set_show_more(false);
        assert!(!config.capture.toolbar.show_more);
        assert!(!config.capture.toolbar.is_default());

        let encoded = config.to_toml().unwrap();
        let decoded = Config::from_toml(&encoded).unwrap();
        assert_eq!(decoded.capture.toolbar, config.capture.toolbar);

        config
            .capture
            .toolbar
            .sync_annotation_toolbar(&mut config.annotations);
        assert_eq!(
            config.annotations.toolbar_order.len(),
            AnnotationTool::ALL.len()
        );

        assert!(config.capture.toolbar.show_item(ToolbarItem::Scroll).is_some());
        assert!(!config.capture.toolbar.hidden.contains(&ToolbarItem::Scroll));

        config.capture.toolbar.reset();
        assert!(config.capture.toolbar.is_default());
    }

    #[test]
    fn toolbar_config_dnd_methods_handle_reordering_showing_hiding_and_dividers() {
        let mut tb = ToolbarConfig::default();

        // move_slot_to: moving left, moving right, moving to end, no-op on self
        let copy_ix = tb
            .slots
            .iter()
            .position(|slot| *slot == ToolbarSlot::Item(ToolbarItem::Copy))
            .unwrap();
        assert!(!tb.move_slot_to(copy_ix, copy_ix));
        assert!(!tb.move_slot_to(copy_ix, copy_ix + 1));
        assert!(tb.move_slot_to(copy_ix, 0));
        assert_eq!(tb.slots[0], ToolbarSlot::Item(ToolbarItem::Copy));
        let len = tb.slots.len();
        assert!(tb.move_slot_to(0, len));
        assert_eq!(tb.slots.last(), Some(&ToolbarSlot::Item(ToolbarItem::Copy)));

        // move_slot_to cleans up adjacent dividers via sanitize
        assert!(tb.insert_divider_at(1));
        assert_eq!(tb.slots[1], ToolbarSlot::Divider);
        assert!(!tb.insert_divider_at(0));
        assert!(!tb.insert_divider_at(1));
        assert!(!tb.insert_divider_at(2));
        assert!(!tb.insert_divider_at(tb.slots.len()));

        // hide_item_at_pool_pos and move_hidden_item
        assert!(tb.hide_item_at_pool_pos(0, None));
        let first_hidden = tb.hidden[0];
        let second_ix = tb
            .slots
            .iter()
            .position(|slot| matches!(slot, ToolbarSlot::Item(_)))
            .unwrap();
        assert!(tb.hide_item_at_pool_pos(second_ix, Some(0)));
        assert_eq!(tb.hidden.len(), 2);
        let top_hidden = tb.hidden[0];
        assert_ne!(top_hidden, first_hidden);
        assert!(tb.move_hidden_item(top_hidden, 2));
        assert_eq!(tb.hidden, vec![first_hidden, top_hidden]);
        assert!(!tb.move_hidden_item(ToolbarItem::Copy, 0));

        // show_item_at
        assert!(tb.show_item_at(top_hidden, 0));
        assert_eq!(tb.slots[0], ToolbarSlot::Item(top_hidden));
        assert!(!tb.show_item_at(top_hidden, 0));

        // show_more_at
        tb.set_show_more(false);
        assert!(tb.show_more_at(1));
        assert!(tb.show_more);
        assert_eq!(tb.slots[1], ToolbarSlot::More);
        let end = tb.slots.len();
        assert!(tb.show_more_at(end));
        assert_eq!(tb.slots.last(), Some(&ToolbarSlot::More));

        // Refuse hiding the last visible item
        while tb.visible_item_count() > 1 {
            let ix = tb
                .slots
                .iter()
                .position(|slot| matches!(slot, ToolbarSlot::Item(_)))
                .unwrap();
            assert!(tb.hide_item_at_pool_pos(ix, None));
        }
        let last_ix = tb
            .slots
            .iter()
            .position(|slot| matches!(slot, ToolbarSlot::Item(_)))
            .unwrap();
        assert!(!tb.hide_item_at_pool_pos(last_ix, None));
    }

    #[test]
    fn newly_added_annotation_tools_join_annotation_group_in_existing_configs() {
        let old_toml = r#"
[capture.toolbar]
slots = ["rect", "arrow", "line", "pen", "mosaic", "text", "step", "more", "divider", "undo", "clear", "divider", "scroll", "record_animation", "record_video", "edit", "divider", "ocr", "pin", "save", "cancel", "copy"]
"#;
        let config = Config::from_toml(old_toml).unwrap();
        let slots = &config.capture.toolbar.slots;
        let step_ix = slots
            .iter()
            .position(|s| *s == ToolbarSlot::Item(ToolbarItem::Step))
            .unwrap();
        let more_ix = slots
            .iter()
            .position(|s| *s == ToolbarSlot::More)
            .unwrap();
        assert_eq!(slots[step_ix + 1], ToolbarSlot::Item(ToolbarItem::Spotlight));
        assert_eq!(slots[step_ix + 2], ToolbarSlot::Item(ToolbarItem::Loupe));
        assert!(step_ix + 2 < more_ix);
    }
}
