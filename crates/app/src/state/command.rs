//! Everything the user can do that needs no further input: one list behind menus, shortcuts and the command palette.

use std::collections::BTreeMap;

use rslicer_ui::{Icon, fuzzy};

macro_rules! commands {
    ($($group:ident { $($name:ident $id:literal $title:literal $icon:ident $keys:literal;)* })*) => {
        #[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, PartialOrd, Ord)]
        pub enum Command { $($($name,)*)* }

        impl Command {
            pub const ALL: &'static [Command] = &[$($(Command::$name,)*)*];

            fn facts(self) -> (Group, &'static str, &'static str, Icon, &'static str) {
                match self { $($(Command::$name => (Group::$group, $id, $title, Icon::$icon, $keys),)*)* }
            }
        }
    };
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Group {
    File,
    Edit,
    View,
    Object,
    Plate,
    Print,
    Help,
}

impl Group {
    pub const ALL: [Group; 7] =
        [Self::File, Self::Edit, Self::View, Self::Object, Self::Plate, Self::Print, Self::Help];

    pub fn title(self) -> &'static str {
        match self {
            Self::File => "File",
            Self::Edit => "Edit",
            Self::View => "View",
            Self::Object => "Object",
            Self::Plate => "Plate",
            Self::Print => "Print",
            Self::Help => "Help",
        }
    }
}

commands! {
    File {
        New "new" "New project" FilePlus "cmd+N";
        Open "open" "Open project or model…" FolderOpen "cmd+O";
        Import "import" "Add model to plate…" Import "cmd+I";
        Save "save" "Save project" Save "cmd+S";
        SaveAs "save-as" "Save project as…" Save "cmd+shift+S";
        Preferences "preferences" "Preferences" Settings "cmd+,";
    }
    Edit {
        Undo "undo" "Undo" Undo2 "cmd+Z";
        Redo "redo" "Redo" Redo2 "cmd+shift+Z";
        Copy "copy" "Copy" Copy "cmd+C";
        Paste "paste" "Paste" StickyNote "cmd+V";
        Duplicate "duplicate" "Duplicate" Copy "cmd+D";
        Delete "delete" "Delete" Trash2 "delete";
        SelectAll "select-all" "Select everything on the plate" SquareDashed "cmd+A";
        Deselect "deselect" "Deselect" X "";
        Palette "palette" "Search anything" Command "cmd+K";
        FindSetting "find-setting" "Find a setting" Search "cmd+F";
    }
    View {
        Prepare "prepare" "Prepare" Box "cmd+1";
        Preview "preview" "Preview" Layers "cmd+2";
        Printers "printers" "Printers" Printer "cmd+3";
        Focus "focus" "Focus on the plate" Maximize "cmd+.";
        LeftPanel "left-panel" "Left panel" PanelLeft "cmd+alt+1";
        RightPanel "right-panel" "Inspector" PanelRight "cmd+alt+2";
        Frame "frame" "Frame selection" Maximize "Z";
        ViewDefault "view-default" "Default view" Orbit "alt+0";
        ViewTop "view-top" "View from top" Square "alt+1";
        ViewBottom "view-bottom" "View from below" Square "alt+2";
        ViewFront "view-front" "View from front" Square "alt+3";
        ViewBack "view-back" "View from back" Square "alt+4";
        ViewLeft "view-left" "View from left" Square "alt+5";
        ViewRight "view-right" "View from right" Square "alt+6";
        Orthographic "orthographic" "Orthographic or perspective" Box "alt+7";
        Overhangs "overhangs" "Highlight overhangs" Triangle "O";
        Section "section" "Section view" Slice "X";
        GcodeText "gcode-text" "G-code text" Type "C";
    }
    Object {
        Select "select" "Select" SquareDashed "V";
        Move "move" "Move" Move "M";
        Rotate "rotate" "Rotate" Rotate3d "R";
        Scale "scale" "Scale" Scaling "S";
        PlaceOnFace "place-on-face" "Place on face" PlaceFace "F";
        Measure "measure" "Measure" Ruler "U";
        LayerHeights "layer-heights" "Layer heights" Layers2 "H";
        Cut "cut" "Cut" Scissors "K";
        Simplify "simplify" "Simplify" Triangle "";
        Combine "combine" "Join or subtract" Boolean "";
        Carve "carve" "Apply cut-outs" Combine "";
        Repair "repair" "Repair" Wrench "";
        BrimEars "brim-ears" "Brim ears" BrimEars "B";
        PaintSupports "paint-supports" "Paint supports" Supports "P";
        PaintSeam "paint-seam" "Paint seam" Seam "";
        PaintColor "paint-color" "Paint color" PaintBucket "N";
        PaintFuzzy "paint-fuzzy" "Paint fuzzy skin" Fuzzy "";
        Arrange "arrange" "Arrange plate" LayoutGrid "A";
        FillPlate "fill-plate" "Fill plate with copies" LayoutGrid "";
        Orient "orient" "Orient for printing" Orbit "Q";
        DropToPlate "drop" "Drop to plate" ArrowDownToLine "D";
        MirrorX "mirror-x" "Mirror left to right" FlipHorizontal "";
        MirrorY "mirror-y" "Mirror front to back" FlipHorizontal "";
        MirrorZ "mirror-z" "Mirror top to bottom" FlipHorizontal "";
        ResetTransform "reset-transform" "Reset rotation and scale" RotateCcw "";
        Inches "inches" "Take as inches instead" Ruler "";
        Meters "meters" "Take as meters instead" Ruler "";
        Split "split" "Split into objects" Split "";
        SplitParts "split-parts" "Split into parts" ListTree "";
        Merge "merge" "Combine into one object" Merge "";
        MakeIndependent "independent" "Make copy independent" Boxes "";
        TogglePrintable "toggle-printable" "Print or skip" Eye "E";
        AddCube "add-cube" "Add cube" Box "";
        AddCylinder "add-cylinder" "Add cylinder" Cylinder "";
        AddSphere "add-sphere" "Add sphere" Circle "";
        AddCone "add-cone" "Add cone" Cone "";
        AddText "add-text" "Add text" Type "T";
        AddDrawing "add-drawing" "Add drawing" Image "";
        AddTorus "add-torus" "Add torus" Torus "";
        AddDisc "add-disc" "Add disc" Target "";
    }
    Plate {
        NextPlate "next-plate" "Next plate" ChevronRight "]";
        PreviousPlate "previous-plate" "Previous plate" ChevronLeft "[";
        NewPlate "new-plate" "Add plate" Plus "";
        DuplicatePlate "duplicate-plate" "Duplicate plate" Copy "";
        DeletePlate "delete-plate" "Delete plate" Trash2 "";
        LockPlate "lock-plate" "Lock or unlock plate" Lock "";
    }
    Print {
        Slice "slice" "Slice plate" Layers "cmd+R";
        SliceAnyway "slice-anyway" "Slice anyway" TriangleAlert "";
        SliceAll "slice-all" "Slice all plates" Layers "cmd+shift+R";
        AutoSlice "auto-slice" "Slice automatically" RefreshCw "";
        StopSlicing "stop-slicing" "Stop slicing" X "";
        Print "print" "Print…" Printer "cmd+P";
        SendFile "send-file" "Send without printing…" ArrowUp "";
        ExportGcode "export-gcode" "Export G-code…" Download "cmd+G";
        AddPrinter "add-printer" "Add a printer…" Plus "";
        Calibrate "calibrate" "Calibrate" FlaskConical "";
        Library "library" "Library" BookOpen "";
        Libraries "libraries" "Preset libraries" BookOpen "";
    }
    Help {
        Shortcuts "shortcuts" "Keyboard shortcuts" Keyboard "?";
    }
}

impl Command {
    pub fn group(self) -> Group {
        self.facts().0
    }

    /// Stable name for files.
    pub fn id(self) -> &'static str {
        self.facts().1
    }

    pub fn title(self) -> &'static str {
        self.facts().2
    }

    pub fn icon(self) -> Icon {
        self.facts().3
    }

    pub fn default_keys(self) -> &'static str {
        self.facts().4
    }

    pub fn from_id(id: &str) -> Option<Self> {
        Self::ALL.iter().copied().find(|c| c.id() == id)
    }
}

/// Which keys run which command. Keys are written "cmd+shift+S"; "cmd" is Ctrl outside macOS.
pub struct Shortcuts {
    /// Differences from the defaults, by command id. Empty for "none".
    custom: BTreeMap<String, String>,
}

impl Shortcuts {
    pub fn new(custom: BTreeMap<String, String>) -> Self {
        Self { custom }
    }

    pub fn custom(&self) -> &BTreeMap<String, String> {
        &self.custom
    }

    pub fn keys(&self, command: Command) -> &str {
        self.custom.get(command.id()).map_or(command.default_keys(), String::as_str)
    }

    pub fn command(&self, keys: &str) -> Option<Command> {
        Command::ALL.iter().copied().find(|c| !keys.is_empty() && self.keys(*c).eq_ignore_ascii_case(keys))
    }

    /// Gives `keys` to `command`, taking them from whoever had them. Returns the command that lost them.
    pub fn bind(&mut self, command: Command, keys: &str) -> Option<Command> {
        let previous = self.command(keys).filter(|c| *c != command);
        if let Some(previous) = previous {
            self.set(previous, "");
        }
        self.set(command, keys);
        previous
    }

    fn set(&mut self, command: Command, keys: &str) {
        if keys.eq_ignore_ascii_case(command.default_keys()) {
            self.custom.remove(command.id());
        } else {
            self.custom.insert(command.id().into(), keys.into());
        }
    }

    pub fn reset(&mut self) {
        self.custom.clear();
    }
}

/// Commands matching a query, for the shortcuts sheet.
pub fn matching(query: &str) -> impl Iterator<Item = Command> {
    Command::ALL
        .iter()
        .copied()
        .filter(move |c| query.trim().is_empty() || fuzzy::score_with(query, c.title(), c.id()).is_some())
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;

    use super::*;

    #[test]
    fn ids_and_default_keys_are_unique() {
        let ids: HashSet<_> = Command::ALL.iter().map(|c| c.id()).collect();
        assert_eq!(ids.len(), Command::ALL.len());
        let keys: Vec<_> = Command::ALL.iter().map(|c| c.default_keys()).filter(|k| !k.is_empty()).collect();
        assert_eq!(keys.iter().collect::<HashSet<_>>().len(), keys.len());
        for &command in Command::ALL {
            assert_eq!(Command::from_id(command.id()), Some(command));
        }
    }

    #[test]
    fn rebinding_takes_keys_from_their_owner() {
        let mut s = Shortcuts::new(BTreeMap::new());
        assert_eq!(s.command("cmd+d"), Some(Command::Duplicate));
        assert_eq!(s.bind(Command::Arrange, "cmd+D"), Some(Command::Duplicate));
        assert_eq!((s.keys(Command::Duplicate), s.keys(Command::Arrange)), ("", "cmd+D"));
        assert_eq!(s.command("A"), None);
        s.bind(Command::Arrange, "A");
        assert!(!s.custom().contains_key("arrange"), "defaults are not stored");
    }
}
