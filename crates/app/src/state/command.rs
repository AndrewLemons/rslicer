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

/// The menu that a command is in, which is also where the list of shortcuts has it.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Group {
    File,
    Edit,
    View,
    Object,
    Plate,
    Printers,
    Window,
    Help,
}

impl Group {
    pub const ALL: [Group; 8] = [
        Self::File,
        Self::Edit,
        Self::View,
        Self::Object,
        Self::Plate,
        Self::Printers,
        Self::Window,
        Self::Help,
    ];

    pub fn title(self) -> &'static str {
        match self {
            Self::File => "File",
            Self::Edit => "Edit",
            Self::View => "View",
            Self::Object => "Object",
            Self::Plate => "Plate",
            Self::Printers => "Printers",
            Self::Window => "Window",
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
        SaveAs "save-as" "Save project as…" SaveAll "cmd+shift+S";
        Reveal "reveal" "Show project in its folder" Folder "";
        ExportGcode "export-gcode" "Export G-code…" Download "cmd+G";
        CloseFile "close-file" "Close G-code file" X "";
        Preferences "preferences" "Preferences" Settings "cmd+,";
        Quit "quit" "Quit" Power "cmd+Q";
    }
    Edit {
        Undo "undo" "Undo" Undo2 "cmd+Z";
        Redo "redo" "Redo" Redo2 "cmd+shift+Z";
        Copy "copy" "Copy" Copy "cmd+C";
        Paste "paste" "Paste" ClipboardPaste "cmd+V";
        Duplicate "duplicate" "Duplicate" CopyPlus "cmd+D";
        Delete "delete" "Delete" Trash2 "delete";
        SelectAll "select-all" "Select everything on the plate" SquareCheck "cmd+A";
        Deselect "deselect" "Deselect" Square "";
        Palette "palette" "Search anything" Search "cmd+K";
        FindSetting "find-setting" "Find a setting" SlidersHorizontal "cmd+F";
    }
    View {
        Prepare "prepare" "Prepare" Blocks "cmd+1";
        Preview "preview" "Preview" Route "cmd+2";
        Printers "printers" "Printers" Printer "cmd+3";
        Focus "focus" "Focus on the plate" Scan "cmd+.";
        LeftPanel "left-panel" "Left panel" PanelLeft "cmd+alt+1";
        RightPanel "right-panel" "Inspector" PanelRight "cmd+alt+2";
        Frame "frame" "Frame selection" Maximize "Z";
        ViewDefault "view-default" "Default view" Axes "alt+0";
        ViewTop "view-top" "View from top" Axes "alt+1";
        ViewBottom "view-bottom" "View from below" Axes "alt+2";
        ViewFront "view-front" "View from front" Axes "alt+3";
        ViewBack "view-back" "View from back" Axes "alt+4";
        ViewLeft "view-left" "View from left" Axes "alt+5";
        ViewRight "view-right" "View from right" Axes "alt+6";
        Orthographic "orthographic" "Parallel projection" Perspective "alt+7";
        Overhangs "overhangs" "Highlight overhangs" Overhang "O";
        Section "section" "Section view" Section "X";
        GcodeText "gcode-text" "G-code text" Code "C";
        DefaultLines "default-lines" "Show the default toolpaths" RotateCcw "";
    }
    Object {
        Select "select" "Select" MousePointer "V";
        Move "move" "Move" Move "M";
        Rotate "rotate" "Rotate" Rotate3d "R";
        Scale "scale" "Scale" Scaling "S";
        PlaceOnFace "place-on-face" "Lay flat" LayFlat "F";
        Orient "orient" "Orient for printing" Orient "Q";
        DropToPlate "drop" "Drop to plate" ArrowDownToLine "D";
        MirrorX "mirror-x" "Mirror left to right" FlipHorizontal "";
        MirrorY "mirror-y" "Mirror front to back" FlipHorizontal "";
        MirrorZ "mirror-z" "Mirror top to bottom" FlipHorizontal "";
        ResetTransform "reset-transform" "Reset rotation and scale" RotateCcw "";
        Cut "cut" "Cut" Scissors "K";
        PaintSupports "paint-supports" "Paint supports" Supports "P";
        PaintSeam "paint-seam" "Paint seam" Seam "";
        PaintColor "paint-color" "Paint color" Palette "N";
        PaintFuzzy "paint-fuzzy" "Paint fuzzy skin" Fuzzy "";
        Measure "measure" "Measure" Ruler "U";
        LayerHeights "layer-heights" "Layer heights" LayerHeights "H";
        BrimEars "brim-ears" "Brim ears" BrimEars "B";
        Split "split" "Split into objects" Split "";
        SplitParts "split-parts" "Split into parts" Component "";
        Merge "merge" "Combine into one object" Merge "";
        MakeIndependent "independent" "Make copy independent" Unlink "";
        Combine "combine" "Join or subtract" Boolean "";
        Carve "carve" "Apply cut-outs" Combine "";
        Simplify "simplify" "Simplify" Triangle "";
        Repair "repair" "Repair" Wrench "";
        Inches "inches" "Take as inches instead" Inches "";
        Meters "meters" "Take as meters instead" Meters "";
        Rename "rename" "Rename" Pencil "F2";
        EditLettering "edit-lettering" "Change text or drawing" Type "";
        OwnSettings "own-settings" "Settings for the selection" SlidersHorizontal "";
        AddRange "add-range" "Add height range" HeightRange "";
        TogglePrintable "toggle-printable" "Print this object" Ban "E";
        MoveUp "move-up" "Move up in the list" ArrowUp "";
        MoveDown "move-down" "Move down in the list" ArrowDown "";
        AddCube "add-cube" "Add cube" Box "";
        AddCylinder "add-cylinder" "Add cylinder" Cylinder "";
        AddSphere "add-sphere" "Add sphere" Circle "";
        AddCone "add-cone" "Add cone" Cone "";
        AddTorus "add-torus" "Add torus" Torus "";
        AddDisc "add-disc" "Add disc" Target "";
        AddText "add-text" "Add text" Type "T";
        AddDrawing "add-drawing" "Add drawing" Image "";
    }
    Plate {
        Slice "slice" "Slice plate" Slice "cmd+R";
        SliceAnyway "slice-anyway" "Slice anyway" TriangleAlert "";
        SliceAll "slice-all" "Slice all plates" SliceAll "cmd+shift+R";
        StopSlicing "stop-slicing" "Stop slicing" X "";
        AutoSlice "auto-slice" "Slice automatically" Zap "";
        Print "print" "Print…" Play "cmd+P";
        SendFile "send-file" "Send without printing…" Upload "";
        Arrange "arrange" "Arrange plate" LayoutGrid "A";
        FillPlate "fill-plate" "Fill plate with copies" Grid3x3 "";
        NextPlate "next-plate" "Next plate" ChevronRight "]";
        PreviousPlate "previous-plate" "Previous plate" ChevronLeft "[";
        NewPlate "new-plate" "Add plate" Plus "";
        DuplicatePlate "duplicate-plate" "Duplicate plate" CopyPlus "";
        RenamePlate "rename-plate" "Rename plate" Pencil "";
        PlateLeft "plate-left" "Move plate left" ArrowLeft "";
        PlateRight "plate-right" "Move plate right" ArrowRight "";
        LockPlate "lock-plate" "Lock plate" Lock "";
        DeletePlate "delete-plate" "Delete plate" Trash2 "";
    }
    Printers {
        AddPrinter "add-printer" "Add a printer…" Plus "";
        Calibrate "calibrate" "Calibrate" FlaskConical "";
        Library "library" "Library" Library "";
        Libraries "libraries" "Preset libraries" BookOpen "";
    }
    Window {
        Minimize "minimize" "Minimize" Minus "cmd+M";
        FullScreen "full-screen" "Full screen" Expand "";
    }
    Help {
        Shortcuts "shortcuts" "Keyboard shortcuts" Keyboard "?";
        Website "website" "rslicer on GitHub" ExternalLink "";
        Report "report" "Report a problem…" Bug "";
        CheckUpdates "check-updates" "Check for updates" RefreshCw "";
        About "about" "About rslicer" Info "";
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

    /// The same below a heading that says what is done: "Cube" for "Add cube".
    pub fn short_title(self) -> String {
        let name = self.title().trim_start_matches("Add ");
        name[..1].to_uppercase() + &name[1..]
    }

    /// Whether a check mark tells how things are now, for which `Workspace::is_on` is asked.
    pub fn is_switch(self) -> bool {
        use Command::*;
        matches!(
            self,
            LeftPanel
                | RightPanel
                | Focus
                | Prepare
                | Preview
                | Printers
                | Orthographic
                | Overhangs
                | Section
                | GcodeText
                | AutoSlice
                | TogglePrintable
                | LockPlate
        )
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
        let previous = self.owner(keys, command);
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

    /// Who has these keys, apart from `command` itself.
    pub fn owner(&self, keys: &str, command: Command) -> Option<Command> {
        self.command(keys).filter(|owner| *owner != command)
    }

    pub fn is_custom(&self, command: Command) -> bool {
        self.custom.contains_key(command.id())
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
    fn one_icon_has_one_meaning() {
        use Command::*;
        // What means the same: where to look from, turning over, a further one, a name, away with it, and so on.
        let alike: [&[Command]; 10] = [
            &[ViewDefault, ViewTop, ViewBottom, ViewFront, ViewBack, ViewLeft, ViewRight],
            &[MirrorX, MirrorY, MirrorZ],
            &[Rename, RenamePlate],
            &[Delete, DeletePlate],
            &[Duplicate, DuplicatePlate],
            &[NewPlate, AddPrinter],
            &[CloseFile, StopSlicing],
            &[DefaultLines, ResetTransform],
            &[EditLettering, AddText],
            &[FindSetting, OwnSettings],
        ];
        for (at, one) in Command::ALL.iter().enumerate() {
            for other in &Command::ALL[..at] {
                let is_alike = alike.iter().any(|group| group.contains(one) && group.contains(other));
                assert!(is_alike || one.icon() != other.icon(), "{one:?} and {other:?} have the same icon");
            }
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
