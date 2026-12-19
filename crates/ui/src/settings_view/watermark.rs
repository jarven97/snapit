//! Watermark settings page and template selector.

use std::rc::Rc;

use gpui_kit::AppContext as _;
use gpui_kit::assets::IconName as LucideIcon;
use gpui_kit::component::{
    Icon, IndexPath, Sizable as _,
    button::Button,
    searchable_list::SearchableVec,
    select::{Select, SelectEvent, SelectState},
    setting::{SettingField, SettingGroup, SettingItem, SettingPage},
};
use gpui_kit::{
    AnyElement, App, Context, ElementId, Entity, IntoElement, SharedString, Styled as _,
    Subscription, Window, px,
};
#[cfg(test)]
use snapit_store::WatermarkPreset;
use snapit_store::{WatermarkConfig, WatermarkTarget};

use crate::host::SnapItUiHost;

use super::SettingsView;

#[cfg(test)]
pub(super) const WATERMARK_PREVIEW_FRAME_WIDTH: f32 = 512.0;
#[cfg(test)]
pub(super) const WATERMARK_PREVIEW_FRAME_HEIGHT: f32 = 288.0;

#[derive(Clone)]
struct TargetTemplateChoice {
    value: Option<String>,
    title: SharedString,
}

impl gpui_kit::component::searchable_list::SearchableListItem for TargetTemplateChoice {
    type Value = Option<String>;

    fn title(&self) -> SharedString {
        self.title.clone()
    }

    fn value(&self) -> &Self::Value {
        &self.value
    }
}

struct WatermarkTemplateSelect {
    state: Entity<SelectState<SearchableVec<TargetTemplateChoice>>>,
    _subscription: Subscription,
}

impl SettingsView {
    pub(super) fn watermark_page(&mut self, cx: &mut Context<Self>) -> SettingPage {
        let host = self.host.clone();
        let config = host.config(cx).watermark;
        let mut keywords = watermark_editor_keywords();
        keywords.extend(
            config
                .templates
                .values()
                .map(|template| SharedString::from(template.name.clone())),
        );
        keywords.extend(WatermarkTarget::ALL.map(watermark_target_label));
        let manage_host = host.clone();
        SettingPage::new(t!("settings.page.watermark").to_string())
            .icon(Icon::new(LucideIcon::Stamp))
            .title_suffix(move |window, cx| watermark_manage_button(&manage_host, window, cx))
            .group(
                SettingGroup::new()
                    .title(t!("settings.watermark.group.scope").to_string())
                    .description(t!("settings.watermark.group.scope.desc").to_string())
                    .items(WatermarkTarget::ALL.map(|target| {
                        watermark_target_item(host.clone(), target, keywords.clone())
                    })),
            )
    }
}

/// Page-header action that opens the designer. It edits the first output with a
/// selected template (or Screenshot with the default template as a fallback).
fn watermark_manage_button(
    host: &Rc<dyn SnapItUiHost>,
    _window: &mut Window,
    cx: &mut App,
) -> AnyElement {
    let config = host.config(cx).watermark;
    let target = WatermarkTarget::ALL
        .into_iter()
        .find(|target| config.selected_template_id(*target).is_some())
        .unwrap_or(WatermarkTarget::Screenshot);
    let template_id = config
        .selected_template_id(target)
        .map(str::to_string)
        .unwrap_or_else(|| WatermarkConfig::DEFAULT_TEMPLATE_ID.to_string());
    let preset = config
        .templates
        .get(&template_id)
        .map(|template| template.preset.clone())
        .unwrap_or_default();
    let open_host = host.clone();
    Button::new("watermark-manage")
        .small()
        .outline()
        .label(t!("settings.watermark.manage").to_string())
        .tooltip(t!("settings.watermark.manage.desc").to_string())
        .on_click(move |_, window, cx| {
            open_host.open_watermark_editor(
                window,
                cx,
                target,
                Some(template_id.clone()),
                preset.clone(),
            );
        })
        .into_any_element()
}

fn watermark_target_item(
    host: Rc<dyn SnapItUiHost>,
    target: WatermarkTarget,
    keywords: Vec<SharedString>,
) -> SettingItem {
    let description = match target {
        WatermarkTarget::Screenshot => t!("settings.watermark.screenshots.desc").to_string(),
        WatermarkTarget::Animation => t!("settings.watermark.animations.desc").to_string(),
        WatermarkTarget::Video => t!("settings.watermark.videos.desc").to_string(),
    };
    SettingItem::new(
        watermark_target_label(target),
        SettingField::render(move |_, window, cx| {
            watermark_template_select(host.clone(), target, window, cx)
        }),
    )
    .description(description)
    .keywords(keywords)
}

/// One searchable dropdown per output: "不使用" (None) plus every saved template.
fn watermark_template_select(
    host: Rc<dyn SnapItUiHost>,
    target: WatermarkTarget,
    window: &mut Window,
    cx: &mut App,
) -> AnyElement {
    let config = host.config(cx).watermark;
    let mut choices = vec![TargetTemplateChoice {
        value: None,
        title: t!("settings.watermark.template.none").to_string().into(),
    }];
    choices.extend(
        crate::watermark_editor::template_choices(&config)
            .into_iter()
            .map(|choice| TargetTemplateChoice {
                value: Some(choice.value),
                title: choice.title,
            }),
    );
    let selected = config.selected_template_id(target).map(str::to_string);
    let selected_index = choices
        .iter()
        .position(|choice| choice.value == selected)
        .map(|index| IndexPath::default().row(index));
    let select = window.use_keyed_state(
        ElementId::from(SharedString::from(format!(
            "watermark-template-{}",
            target.as_str()
        ))),
        cx,
        {
            let choices = choices.clone();
            let host = host.clone();
            move |window, cx| {
                let state = cx.new(|cx| {
                    SelectState::new(SearchableVec::from(choices), selected_index, window, cx)
                        .searchable(true)
                });
                let subscription = cx.subscribe_in(
                    &state,
                    window,
                    move |_: &mut WatermarkTemplateSelect,
                          _,
                          event: &SelectEvent<SearchableVec<TargetTemplateChoice>>,
                          _,
                          cx| {
                        let SelectEvent::Confirm(Some(value)) = event else {
                            return;
                        };
                        let id = value.clone();
                        host.update(cx, move |config| {
                            config.watermark.select_template(target, id);
                        });
                    },
                );
                WatermarkTemplateSelect {
                    state,
                    _subscription: subscription,
                }
            }
        },
    );
    select.update(cx, |select, cx| {
        select.state.update(cx, |state, cx| {
            state.set_items(choices.into(), window, cx);
            if state.selected_value() != Some(&selected) {
                state.set_selected_value(&selected, window, cx);
            }
        });
    });
    Select::new(&select.read(cx).state)
        .w(px(240.))
        .menu_width(px(240.))
        .into_any_element()
}

pub(super) fn watermark_editor_keywords() -> Vec<SharedString> {
    let mut keywords = vec![
        SharedString::from("watermark"),
        SharedString::from("水印"),
        t!("settings.watermark.group.editor").to_string().into(),
        t!("settings.watermark.kind").to_string().into(),
        t!("settings.watermark.kind.text").to_string().into(),
        t!("settings.watermark.kind.image").to_string().into(),
        t!("settings.watermark.placement").to_string().into(),
        t!("settings.watermark.placement.top_left")
            .to_string()
            .into(),
        t!("settings.watermark.placement.top_center")
            .to_string()
            .into(),
        t!("settings.watermark.placement.top_right")
            .to_string()
            .into(),
        t!("settings.watermark.placement.middle_left")
            .to_string()
            .into(),
        t!("settings.watermark.placement.center").to_string().into(),
        t!("settings.watermark.placement.middle_right")
            .to_string()
            .into(),
        t!("settings.watermark.placement.bottom_left")
            .to_string()
            .into(),
        t!("settings.watermark.placement.bottom_center")
            .to_string()
            .into(),
        t!("settings.watermark.placement.bottom_right")
            .to_string()
            .into(),
        t!("settings.watermark.margin_x").to_string().into(),
        t!("settings.watermark.margin_y").to_string().into(),
        t!("settings.watermark.rotation").to_string().into(),
        t!("settings.watermark.tiled").to_string().into(),
        t!("settings.watermark.spacing_x").to_string().into(),
        t!("settings.watermark.spacing_y").to_string().into(),
        t!("settings.watermark.text.content").to_string().into(),
        t!("settings.watermark.text.font_size").to_string().into(),
        t!("settings.watermark.text.color").to_string().into(),
        t!("settings.watermark.text.bold").to_string().into(),
        t!("settings.watermark.text.shadow").to_string().into(),
        t!("settings.watermark.text.stroke").to_string().into(),
        t!("settings.watermark.text.background").to_string().into(),
        t!("settings.watermark.text.opacity").to_string().into(),
        t!("settings.watermark.image.source").to_string().into(),
        t!("settings.watermark.image.choose").to_string().into(),
        t!("settings.watermark.image.width").to_string().into(),
        t!("settings.watermark.image.corner_radius")
            .to_string()
            .into(),
        t!("settings.watermark.image.opacity").to_string().into(),
        t!("settings.watermark.preview").to_string().into(),
    ];
    keywords.extend(WatermarkTarget::ALL.into_iter().map(watermark_target_label));
    keywords
}

pub(crate) fn watermark_target_label(target: WatermarkTarget) -> SharedString {
    match target {
        WatermarkTarget::Screenshot => t!("settings.watermark.screenshots"),
        WatermarkTarget::Animation => t!("settings.watermark.animations"),
        WatermarkTarget::Video => t!("settings.watermark.videos"),
    }
    .to_string()
    .into()
}

#[cfg(test)]
pub(super) fn watermark_image_versions(
    preset: &WatermarkPreset,
    image_dir: &std::path::Path,
) -> Vec<Option<(u64, Option<std::time::SystemTime>)>> {
    preset
        .elements
        .iter()
        .filter(|element| element.kind == snapit_store::WatermarkKind::Image)
        .map(|element| {
            std::fs::metadata(image_dir.join(&element.image.source))
                .ok()
                .map(|metadata| (metadata.len(), metadata.modified().ok()))
        })
        .collect()
}

#[cfg(test)]
pub(crate) use crate::watermark_preview::{
    build_watermark_preview, import_watermark_image, watermark_image_dimensions,
    watermark_preview_size,
};

