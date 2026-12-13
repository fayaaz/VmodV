//! Short in-app documentation for each feature, shown in the Help frame below
//! the Groups panel.
//!
//! This is the Rust successor to the legacy Electron *Info View* panel: that
//! app registered a `{title, body}` pair on each UI element with the
//! `v-infoView` directive and displayed the pair for the element under the
//! pointer. Here the pair is a plain [`HelpTopic`] chosen by the last click,
//! so the text lives in one testable table instead of being scattered across
//! widget markup.

use crate::state::SidePanelTab;

/// A feature with documentation in the Help frame.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum HelpTopic {
    /// The Help frame itself, shown before the user clicks anything.
    #[default]
    Welcome,
    Groups,
    Modules,
    InputLinks,
    AudioLink,
    MidiLink,
    TweenLink,
    DrawLink,
    OscLink,
    StateLink,
    ExpressionLink,
    Gallery,
    Scenes,
    AutoMode,
    LiveOutput,
    Inspector,
    Media,
    Library,
    Quality,
    Output,
    Audio,
    Info,
    Plugins,
    Midi,
    Ndi,
    Osc,
}

impl HelpTopic {
    /// Every topic, in a stable order (also handy for tests and introspection).
    pub const ALL: &'static [Self] = &[
        Self::Welcome,
        Self::Groups,
        Self::Modules,
        Self::InputLinks,
        Self::AudioLink,
        Self::MidiLink,
        Self::TweenLink,
        Self::DrawLink,
        Self::OscLink,
        Self::StateLink,
        Self::ExpressionLink,
        Self::Gallery,
        Self::Scenes,
        Self::AutoMode,
        Self::LiveOutput,
        Self::Inspector,
        Self::Media,
        Self::Library,
        Self::Quality,
        Self::Output,
        Self::Audio,
        Self::Info,
        Self::Plugins,
        Self::Midi,
        Self::Ndi,
        Self::Osc,
    ];

    /// The heading shown above the topic's body.
    pub const fn title(self) -> &'static str {
        match self {
            Self::Welcome => "Welcome",
            Self::Groups => "Groups",
            Self::Modules => "Modules",
            Self::InputLinks => "Input Links",
            Self::AudioLink => "Audio link",
            Self::MidiLink => "MIDI link",
            Self::TweenLink => "Tween link",
            Self::DrawLink => "Draw link",
            Self::OscLink => "OSC link",
            Self::StateLink => "State link",
            Self::ExpressionLink => "Expression",
            Self::Gallery => "Module Gallery",
            Self::Scenes => "Scenes",
            Self::AutoMode => "Auto mode",
            Self::LiveOutput => "Live Output",
            Self::Inspector => "Inspector",
            Self::Media => "Media",
            Self::Library => "Library",
            Self::Quality => "Quality",
            Self::Output => "Output",
            Self::Audio => "Audio",
            Self::Info => "Info",
            Self::Plugins => "Plugins",
            Self::Midi => "MIDI",
            Self::Ndi => "NDI",
            Self::Osc => "OSC",
        }
    }

    /// The explanatory text, ported from the legacy `iVBody` strings and
    /// updated where the Rust shell names things differently.
    pub const fn body(self) -> &'static str {
        match self {
            Self::Welcome => {
                "New here? VmodV performs visuals live — you don't render a video, \
                you play the output as the music plays.\n\
                \n\
                Layers are the horizontal lanes in the Scenes grid (and the outlines in the \
                Groups panel). Each Layer holds one or more Groups, drawn in list order with \
                Layer 1 underneath; each Group holds Modules (shaders, 2D effects, Point10 \
                scenes, video…) in list order. Together they composite into Live Output.\n\
                \n\
                The usual flow:\n\
                1. Play music, then pick the sound in the Audio tab — System audio \
                (loopback) for whatever this machine is playing, or a microphone/interface. \
                The seeded Scenes and their audio links react to its bands, tempo and phrases \
                straight away.\n\
                2. Drive it by hand first: click a column header in the Scenes grid to apply \
                a whole Scene, or click a cell to swap just that Layer. Press Open output \
                (in the bar above the grid) to put the result on a second screen or fullscreen.\n\
                3. Go hands-free with Auto mode: choose a Playlist, Scene order and min/max \
                timing in the bar above the grid, then press Start Auto mode. Each Layer \
                advances on its own schedule and crossfades to its next Scene, so Background, \
                Foreground and Effects change independently.\n\
                4. Make it yours: drag a tile from the Module Gallery onto a Group (or \
                double-click it to add it to the focused Group), select the Module to tweak \
                it in the Inspector, and use + link to drive a control from audio, MIDI, \
                a Tween or Draw.\n\
                \n\
                This Help frame explains whatever you clicked last — a Group, tab, Gallery \
                tile or Scene cell. Press F1 for keyboard shortcuts."
            }
            Self::Groups => {
                "Groups contain Modules. Modules within Groups can be rearranged to change \
                the drawing order.\n\
                \n\
                Groups are stacked into Layers: each Layer can hold one or more Groups, and \
                the panel's layer outline shows which Groups belong together. Layers draw in \
                order, Layer 1 underneath, so a Background Layer, a Foreground Layer and an \
                Effects Layer build one image in Live Output.\n\
                \n\
                Select several Groups with Ctrl/Cmd- or Shift-click and drag them onto a Scene \
                cell to copy the whole selection into that Layer. Right-click a Layer header \
                to save the selected Groups into that Layer of the applied Scene."
            }
            Self::Modules => {
                "Modules are the visuals that render inside a Group. Drag a tile from the \
                Module Gallery onto a Group to add one, or double-click the tile to add it to the \
                focused Group. Select a Module to edit its properties in the Inspector, link its \
                controls to audio, MIDI or tweens, reorder it with its drag handle, or remove it with x."
            }
            Self::InputLinks => {
                "Input Links automate a Module control. Select a Module in the Inspector, then \
                click + link on one of its controls to drive it from an audio feature, the \
                detected BPM, Draw, a Tween, MIDI or OSC. Use the editor to set the source, its \
                range and an optional expression, then click x to remove the link."
            }
            Self::AudioLink => {
                "Audio links drive a Module control from the analysed audio: a band such as \
                kick, bass, mid or treble, RMS, spectral features, or the detected BPM. Pick a \
                feature, then set its Min/Max and smoothing to shape how the value moves."
            }
            Self::MidiLink => {
                "MIDI links learn a CC or note from a device and use it to drive the control. Click \
                Learn, move the control on your MIDI device, then save the link; Forget releases it. \
                The toggles in the MIDI tab decide which devices and MIDI Clock are accepted."
            }
            Self::TweenLink => {
                "Tween links animate a control from one value to another over time. Edit the \
                keyframes and durations, then choose whether the cycle follows seconds or BPM; it \
                can loop or play once."
            }
            Self::DrawLink => {
                "Draw links drive a control from a freehand curve you sketch. Draw the shape across \
                the pad, set its duration, and the value follows the curve each cycle."
            }
            Self::OscLink => {
                "OSC links read a value written to a state path by an incoming OSC address. Click \
                Use OSC to fill the default path, or type the path that your OSC messages write to."
            }
            Self::StateLink => {
                "State links read a value straight from an engine state path, such as modules/active. \
                Use one when another Module or Scene writes the value you want to follow."
            }
            Self::ExpressionLink => {
                "Expressions shape the incoming value with JavaScript-style math. `value` is the \
                incoming number: `value * 3` triples it, `value / 2` halves it. The identity value \
                removes the assignment."
            }
            Self::Gallery => {
                "The Module Gallery displays all available Modules. A module can be dragged \
                into a Group. Double clicking a Module will add it to the currently focused Group."
            }
            Self::Scenes => {
                "A Scene is a full snapshot of the app: every Group, Module, Input Link, \
                Expression, Tween and MIDI device, saved as preset JSON.\n\
                \n\
                The grid — Scenes are columns, Layers are lanes:\n\
                - Click a column header to apply a whole Scene.\n\
                - Click a cell to swap only that Layer, and every Group in it.\n\
                - The dot in a cell's corner turns that cell off for Auto mode (shown OFF); \
                manual clicks still use it. A red column dot excludes the whole Scene.\n\
                \n\
                Auto mode, hands-free: pick a Playlist, Scene order (In order or Random) and \
                Timing — Seconds or Bars, with min, max and fade — in the bar above the grid, \
                then press Start Auto mode. Each Layer waits its own random dwell between min \
                and max, may switch early on a musical phrase change (the longer it has \
                played, the likelier), and crossfades to its next Scene. Press Stop Auto mode \
                to take manual control again. See the Auto mode help for the full checklist.\n\
                \n\
                Standalone Scenes: right-click a Scene header to make it standalone (its \
                header and cells are highlighted). Auto mode then only ever shows it \
                whole-screen — when a Layer advances onto it, every Layer follows — and when \
                its time runs out all Layers move on together.\n\
                \n\
                Editing: Ctrl-drag a grid cell onto another Scene to copy its Layer exactly. \
                A Scene JSON can be opened like a preset, and all Scenes can be exported and \
                imported as a playlist JSON."
            }
            Self::AutoMode => {
                "Auto mode performs the Scenes grid for you, one Layer at a time.\n\
                \n\
                Set it up in the bar above the Scenes grid:\n\
                1. Playlist — which set of Scenes plays. Use New Playlist in the dropdown to \
                start a set of your own.\n\
                2. Scene order — In order steps from column to column; Random picks any \
                enabled Scene.\n\
                3. Timing — Seconds, or Bars (4 beats, following the detected BPM). min is \
                the shortest a Layer stays on a cell, max the longest, and fade how long \
                the crossfade takes. Each Layer draws its own dwell between min and max, \
                can switch on a musical phrase change once past min, and always crossfades \
                with Fade while Auto mode runs.\n\
                4. Cells — the dot in a cell's corner excludes that cell from Auto mode only \
                (red, OFF); the red/green dot on a column header excludes the whole Scene. \
                Manual header and cell clicks still use disabled cells and Scenes.\n\
                \n\
                Then press Start Auto mode. Layers advance independently, so a Background \
                from one Scene can play under Foreground and Effects from others. Standalone \
                Scenes (highlighted columns) are the exception: they take over whole-screen, \
                and all Layers move on together when their time ends.\n\
                \n\
                Press Stop Auto mode (the same button, or Scene menu) to keep the current \
                mix and drive the grid by hand again."
            }
            Self::LiveOutput => {
                "The Live Output is the composited frame from all enabled Groups, \
                rendered in real time. It is the source used for screenshots and Scene previews. \
                 The Output picker above it can instead show a single Group's canvas, a \
                 module's output, or a live input (camera, screen capture or video) — the \
                 legacy Canvas Debugger list. The picker is only a viewer: the real output \
                 window always shows the composited main frame."
            }
            Self::Inspector => {
                "The Inspector shows the properties of the selected Module. Select a \
                Module in a Group or a Gallery tile to edit its values here. Each control can be \
                linked to audio, MIDI, expressions or tweens with Input Links."
            }
            Self::Media => {
                "The Media panel shows the audio and video sources available to VmodV. \
                Use it to select capture devices, cameras and media files."
            }
            Self::Library => {
                "The Library browses the media tree of the active project profile. Pick \
                an image or video here to fill a texture property in the Inspector."
            }
            Self::Quality => {
                "Quality sets the internal render resolution. Lower values trade image \
                detail for frame rate."
            }
            Self::Output => {
                "Output configures the render target and presentation settings for the \
                live output."
            }
            Self::Audio => {
                "The Audio panel shows live analysis of the audio input: bands, tempo, \
                phrase and features. Select an input device in the Media panel, then link these \
                values to Module controls."
            }
            Self::Info => {
                "Info shows the current engine adapter, backend, frame size, output and \
                audio status, together with any engine errors from this session."
            }
            Self::Plugins => {
                "The Plugins panel lists all available JavaScript plugins. Plugins are \
                opt-in: enabling the master switch consents to running them."
            }
            Self::Midi => {
                "Configure your MIDI inputs here. Use the toggles to accept MIDI inputs \
                (CC/notes) and MIDI Clock per device."
            }
            Self::Ndi => {
                "Configure your NDI settings here. Click Discover Sources to search for NDI \
                sources available on your network. Click Enable to create an NDI receiver so VmodV \
                can consume the NDI source. Once a receiver has been created, click Remove Receiver \
                to stop VmodV consuming the NDI source."
            }
            Self::Osc => {
                "The OSC panel configures OSC listeners. Add a host and port to receive OSC \
                messages and link them to Module controls."
            }
        }
    }

    /// The documentation to show when a right-panel tab is clicked.
    pub const fn from_side_panel_tab(tab: SidePanelTab) -> Self {
        match tab {
            SidePanelTab::Inspector => Self::Inspector,
            SidePanelTab::Media => Self::Media,
            SidePanelTab::Library => Self::Library,
            SidePanelTab::Quality => Self::Quality,
            SidePanelTab::Output => Self::Output,
            SidePanelTab::Audio => Self::Audio,
            SidePanelTab::Info => Self::Info,
            SidePanelTab::Plugins => Self::Plugins,
            SidePanelTab::Midi => Self::Midi,
            SidePanelTab::Ndi => Self::Ndi,
            SidePanelTab::Osc => Self::Osc,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_topic_has_a_heading_and_some_documentation() {
        for topic in HelpTopic::ALL {
            assert!(!topic.title().is_empty(), "{topic:?} needs a title");
            assert!(!topic.body().is_empty(), "{topic:?} needs a body");
        }
    }

    #[test]
    fn help_text_calls_groups_groups() {
        // Layers are user-facing terminology now (a Layer holds Groups); the
        // legacy "row" wording must still never leak into the documentation.
        for topic in HelpTopic::ALL {
            let lower = topic.body().to_ascii_lowercase();
            let words: Vec<&str> = lower
                .split(|c: char| !c.is_ascii_alphabetic())
                .filter(|word| !word.is_empty())
                .collect();
            for forbidden in ["row", "rows"] {
                assert!(
                    !words.contains(&forbidden),
                    "{topic:?} still says \"{forbidden}\": {}",
                    topic.body()
                );
            }
        }
    }

    #[test]
    fn welcome_tells_a_first_time_user_the_usual_flow() {
        let body = HelpTopic::Welcome.body().to_ascii_lowercase();
        for expected in [
            "audio tab",
            "column header",
            "click a cell",
            "start auto mode",
            "each layer advances on its own",
            "gallery",
            "inspector",
            "1.",
            "2.",
            "3.",
            "4.",
        ] {
            assert!(
                body.contains(expected),
                "Welcome should walk a first-time user through {expected:?}: {}",
                HelpTopic::Welcome.body()
            );
        }
    }

    #[test]
    fn scenes_help_separates_manual_control_from_auto_mode() {
        let body = HelpTopic::Scenes.body().to_ascii_lowercase();
        for expected in [
            "start auto mode",
            "playlist",
            "column header",
            "click a cell",
        ] {
            assert!(
                body.contains(expected),
                "Scenes help should mention {expected:?}: {}",
                HelpTopic::Scenes.body()
            );
        }
    }

    #[test]
    fn auto_mode_help_is_the_hands_free_checklist() {
        let body = HelpTopic::AutoMode.body().to_ascii_lowercase();
        for expected in [
            "playlist",
            "in order",
            "random",
            "seconds",
            "bars",
            "min",
            "max",
            "fade",
            "each layer",
            "stop auto mode",
        ] {
            assert!(
                body.contains(expected),
                "Auto mode help should cover {expected:?}: {}",
                HelpTopic::AutoMode.body()
            );
        }
        assert!(
            HelpTopic::AutoMode.body().contains('\n'),
            "Auto mode help should be broken into scannable lines"
        );
    }

    #[test]
    fn first_run_topics_are_broken_into_scannable_lines() {
        for topic in [HelpTopic::Welcome, HelpTopic::Scenes, HelpTopic::AutoMode] {
            assert!(
                topic.body().contains('\n'),
                "{topic:?} should use line breaks a first-time user can scan, not one wall of text"
            );
        }
    }

    #[test]
    fn every_side_panel_tab_maps_to_its_own_documentation() {
        for tab in SidePanelTab::ALL {
            let topic = HelpTopic::from_side_panel_tab(tab);
            assert_eq!(
                topic.title(),
                tab.title(),
                "the {tab:?} tab must show docs titled after itself"
            );
        }
    }
}
