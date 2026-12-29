use std::borrow::Cow;

use gpui_kit::{AssetSource, Result, SharedString};

gpui_kit::assets::icon_assets!(
    ExtraIcons,
    [
        Crop,
        Save,
        ScanText,
        Video,
        Film,
        CircleStop,
        Keyboard,
        Languages,
        Pin,
        Images,
        Square,
        ArrowUpRight,
        Minus,
        Pencil,
        Grid3x3,
        Type,
        ListOrdered,
        Undo2,
        Eraser,
        Trash,
        Stamp,
        ArrowUp,
        ArrowDown,
        ScrollText,
        ChevronsDown,
        PanelRight,
        RotateCcw,
        Scissors,
        ZoomIn,
        ZoomOut,
        Maximize2,
        Play,
        Pause,
        CircleX,
        Redo2,
        ImagePlus,
        Bold,
        Sun,
        Moon,
        Grid2x2,
        AlignStartVertical,
        AlignCenterVertical,
        AlignCenterHorizontal,
        AlignHorizontalSpaceBetween,
        AlignVerticalSpaceBetween,
        Hand,
        Link
    ]
);

/// The default component icons plus the few extra Lucide icons SnapIt uses.
pub struct AppAssets;

impl AppAssets {
    pub fn load_extra(path: &str) -> Result<Option<Cow<'static, [u8]>>> {
        ExtraIcons.load(path)
    }

    pub fn list_extra(path: &str) -> Result<Vec<SharedString>> {
        ExtraIcons.list(path)
    }
}

impl AssetSource for AppAssets {
    fn load(&self, path: &str) -> Result<Option<Cow<'static, [u8]>>> {
        if let Some(bytes) = Self::load_extra(path)? {
            return Ok(Some(bytes));
        }
        #[cfg(all(feature = "desktop-assets", not(target_family = "wasm")))]
        {
            gpui_kit::assets::Assets.load(path)
        }
        #[cfg(all(feature = "desktop-assets", target_family = "wasm"))]
        {
            gpui_kit::assets::Assets::new(String::new()).load(path)
        }
        #[cfg(not(feature = "desktop-assets"))]
        {
            Ok(None)
        }
    }

    fn list(&self, path: &str) -> Result<Vec<SharedString>> {
        #[allow(unused_mut)]
        let mut paths = Self::list_extra(path)?;
        #[cfg(all(feature = "desktop-assets", not(target_family = "wasm")))]
        {
            paths.extend(gpui_kit::assets::Assets.list(path)?);
        }
        #[cfg(all(feature = "desktop-assets", target_family = "wasm"))]
        {
            paths.extend(gpui_kit::assets::Assets::new(String::new()).list(path)?);
        }
        Ok(paths)
    }
}
