//! The icon set: Lucide outlines plus a few slicing-specific drawings in the same style, stored as SVG bodies.
//!
//! Icons rasterize on first use at the exact pixel size needed, into one white texture each that is tinted when painted.

use std::collections::HashMap;
use std::sync::OnceLock;

use egui::{
    Color32, ColorImage, Context, Id, Painter, Pos2, Rect, TextureHandle, TextureOptions, Vec2, mutex::Mutex,
};
use std::sync::Arc;

static SOURCE: &str = include_str!("../assets/icons/icons.tsv");

/// Every icon, in the order of `assets/icons/icons.tsv`. New ones go to the same place in both.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
#[rustfmt::skip]
pub enum Icon {
    ArrowBigUp, ArrowDown, ArrowDownToLine, ArrowLeft, ArrowRight, ArrowUp, BadgeCheck, BookOpen, Boolean,
    Box, Boxes, BrimEars, Check, ChevronDown, ChevronLeft, ChevronRight, ChevronUp, Circle, CircleCheck,
    Clock, Combine, Command, Cone, Copy, CornerDownLeft, Cylinder, Delete, Download, Droplet, Ellipsis,
    ExternalLink, Eye, EyeOff, File, FilePlus, FlaskConical, FlipHorizontal, FolderOpen, Fuzzy, History,
    Hourglass, House, Image, Import, Infill, Info, Keyboard, Layers, Layers2, LayoutGrid, ListTree, Lock,
    Maximize, Merge, Minus, Move, OctagonX, Option, Orbit, PaintBucket, Paintbrush, Palette, PanelLeft,
    PanelRight, Pause, Pencil, Pin, Plate, Play, Plus, Printer, Redo2, RefreshCw, Rotate3d, RotateCcw, Route,
    Ruler, Save, Scaling, ScanLine, Scissors, Seam, Search, Settings, Shapes, SlidersHorizontal, Split,
    Spool, Square, SquareCheck, SquareDashed, Star, Supports, Target, Torus, Trash2, Triangle, TriangleAlert,
    Type, Undo2, Upload, Waves, GripVertical, CopyPlus, Grid3x3, SaveAll, Scan, Wifi, WifiOff, Wrench, X,
    MousePointer, Lightbulb, Library, SkipBack, SkipForward, Folder, Link, Tag, ListFilter, Power,
    StarFilled, Perspective, LayFlat, Orient, PinFilled, PinOff, Menu, Code, Eraser, Video,
    VideoOff, Section, ClipboardPaste, ArrowLeftRight, AlignLeft, AlignMiddle, AlignRight, AlignBack,
    AlignCenter, AlignFront, Slice, Zap, Gauge, Axes, Ban, Hammer, Mouse, Unlink, Component, Archive, Expand, Spline, Plug, SliceAll, Blocks, LayerHeights, HeightRange, Overhang, Inches, Meters,
    Bug,
}

impl Icon {
    #[rustfmt::skip]
    pub const ALL: &'static [Icon] = &[
        Icon::ArrowBigUp, Icon::ArrowDown, Icon::ArrowDownToLine, Icon::ArrowLeft, Icon::ArrowRight,
        Icon::ArrowUp, Icon::BadgeCheck, Icon::BookOpen, Icon::Boolean, Icon::Box, Icon::Boxes,
        Icon::BrimEars, Icon::Check, Icon::ChevronDown, Icon::ChevronLeft, Icon::ChevronRight,
        Icon::ChevronUp, Icon::Circle, Icon::CircleCheck, Icon::Clock, Icon::Combine, Icon::Command,
        Icon::Cone, Icon::Copy, Icon::CornerDownLeft, Icon::Cylinder, Icon::Delete, Icon::Download,
        Icon::Droplet, Icon::Ellipsis, Icon::ExternalLink, Icon::Eye, Icon::EyeOff, Icon::File,
        Icon::FilePlus, Icon::FlaskConical, Icon::FlipHorizontal, Icon::FolderOpen, Icon::Fuzzy,
        Icon::History, Icon::Hourglass, Icon::House, Icon::Image, Icon::Import, Icon::Infill, Icon::Info,
        Icon::Keyboard, Icon::Layers, Icon::Layers2, Icon::LayoutGrid, Icon::ListTree, Icon::Lock,
        Icon::Maximize, Icon::Merge, Icon::Minus, Icon::Move, Icon::OctagonX, Icon::Option, Icon::Orbit,
        Icon::PaintBucket, Icon::Paintbrush, Icon::Palette, Icon::PanelLeft, Icon::PanelRight, Icon::Pause,
        Icon::Pencil, Icon::Pin, Icon::Plate, Icon::Play, Icon::Plus, Icon::Printer, Icon::Redo2,
        Icon::RefreshCw, Icon::Rotate3d, Icon::RotateCcw, Icon::Route, Icon::Ruler, Icon::Save,
        Icon::Scaling, Icon::ScanLine, Icon::Scissors, Icon::Seam, Icon::Search, Icon::Settings,
        Icon::Shapes, Icon::SlidersHorizontal, Icon::Split, Icon::Spool, Icon::Square, Icon::SquareCheck,
        Icon::SquareDashed, Icon::Star, Icon::Supports, Icon::Target, Icon::Torus, Icon::Trash2,
        Icon::Triangle, Icon::TriangleAlert, Icon::Type, Icon::Undo2, Icon::Upload, Icon::Waves,
        Icon::GripVertical, Icon::CopyPlus, Icon::Grid3x3, Icon::SaveAll, Icon::Scan, Icon::Wifi,
        Icon::WifiOff, Icon::Wrench, Icon::X, Icon::MousePointer, Icon::Lightbulb, Icon::Library,
        Icon::SkipBack, Icon::SkipForward, Icon::Folder, Icon::Link, Icon::Tag,
        Icon::ListFilter, Icon::Power, Icon::StarFilled, Icon::Perspective, Icon::LayFlat, Icon::Orient,
        Icon::PinFilled, Icon::PinOff, Icon::Menu, Icon::Code, Icon::Eraser, Icon::Video,
        Icon::VideoOff, Icon::Section, Icon::ClipboardPaste, Icon::ArrowLeftRight, Icon::AlignLeft,
        Icon::AlignMiddle, Icon::AlignRight, Icon::AlignBack, Icon::AlignCenter, Icon::AlignFront,
        Icon::Slice, Icon::Zap, Icon::Gauge, Icon::Axes, Icon::Ban, Icon::Hammer, Icon::Mouse, Icon::Unlink, Icon::Component, Icon::Archive, Icon::Expand, Icon::Spline, Icon::Plug, Icon::SliceAll, Icon::Blocks, Icon::LayerHeights, Icon::HeightRange, Icon::Overhang, Icon::Inches, Icon::Meters,
        Icon::Bug,
    ];

    fn entry(self) -> (&'static str, &'static str) {
        static TABLE: OnceLock<Vec<(&'static str, &'static str)>> = OnceLock::new();
        TABLE.get_or_init(|| SOURCE.lines().filter_map(|line| line.split_once('\t')).collect())[self as usize]
    }

    /// The file name of the drawing, such as `folder-open`.
    pub fn name(self) -> &'static str {
        self.entry().0
    }

    /// Paints the icon centered in a square of `size` points.
    pub fn paint(self, painter: &Painter, center: Pos2, size: f32, color: Color32) {
        let pixels = (size * painter.pixels_per_point()).round().max(1.0);
        let texture = self.texture(painter.ctx(), pixels as u32);
        // Snapping to whole pixels keeps the strokes crisp.
        let size = pixels / painter.pixels_per_point();
        let min = center - Vec2::splat(size / 2.0);
        let snap = |v: f32| (v * painter.pixels_per_point()).round() / painter.pixels_per_point();
        let rect = Rect::from_min_size(Pos2::new(snap(min.x), snap(min.y)), Vec2::splat(size));
        painter.image(texture.id(), rect, Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)), color);
    }

    /// The same, turned clockwise by `angle` in radians.
    pub fn paint_turned(self, painter: &Painter, center: Pos2, size: f32, color: Color32, angle: f32) {
        if angle == 0.0 {
            return self.paint(painter, center, size, color);
        }
        let pixels = (size * painter.pixels_per_point()).round().max(1.0);
        let texture = self.texture(painter.ctx(), pixels as u32);
        let rect = Rect::from_center_size(center, Vec2::splat(pixels / painter.pixels_per_point()));
        let whole = Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0));
        let mut mesh = egui::Mesh::with_texture(texture.id());
        mesh.add_rect_with_uv(rect, whole, color);
        mesh.rotate(egui::emath::Rot2::from_angle(angle), center);
        painter.add(mesh);
    }

    fn texture(self, ctx: &Context, pixels: u32) -> TextureHandle {
        type Cache = Arc<Mutex<HashMap<(Icon, u32), TextureHandle>>>;
        let cache: Cache = ctx.data_mut(|d| d.get_temp_mut_or_default::<Cache>(Id::NULL).clone());
        let mut cache = cache.lock();
        cache
            .entry((self, pixels))
            .or_insert_with(|| ctx.load_texture(self.name(), self.rasterize(pixels), TextureOptions::LINEAR))
            .clone()
    }

    fn rasterize(self, pixels: u32) -> ColorImage {
        use resvg::{tiny_skia, usvg};
        // 1.5 pt at 18 pt, as the type beside it. Large drawings get relatively thinner strokes.
        let stroke = if pixels as f32 > 48.0 { 1.5 } else { 2.0 };
        let svg = format!(
            r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" width="24" height="24" fill="none" stroke="#fff" stroke-width="{stroke}" stroke-linecap="round" stroke-linejoin="round">{}</svg>"##,
            self.entry().1
        );
        let size = [pixels as usize, pixels as usize];
        let tree = usvg::Tree::from_str(&svg, &usvg::Options::default(), &usvg::Resolvers::default());
        let pixmap = tiny_skia::Pixmap::new(pixels, pixels);
        let (Ok(tree), Some(mut pixmap)) = (tree, pixmap) else {
            return ColorImage::filled(size, Color32::TRANSPARENT);
        };
        let scale = pixels as f32 / 24.0;
        resvg::render(&tree, tiny_skia::Transform::from_scale(scale, scale), &mut pixmap.as_mut());
        ColorImage::from_rgba_premultiplied(size, pixmap.data())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_icon_has_a_drawing() {
        assert_eq!(SOURCE.lines().count(), Icon::ALL.len());
        for &icon in Icon::ALL {
            let image = icon.rasterize(32);
            assert!(image.pixels().iter().any(|p| p.a() > 100), "{} is blank", icon.name());
        }
    }
}
