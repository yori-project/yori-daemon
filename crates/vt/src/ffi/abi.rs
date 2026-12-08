//! The layout test: every declaration in `ffi` against the linked
//! library's own type manifest.

use super::*;
use serde_json::Value;
use std::mem::offset_of;

pub(crate) fn manifest() -> Value {
    // SAFETY: the library returns a NUL-terminated string that lives for
    // the whole process.
    let json = unsafe { std::ffi::CStr::from_ptr(ghostty_type_json()) };
    serde_json::from_slice(json.to_bytes()).expect("the type manifest is JSON")
}

/// A field's type as the manifest describes it.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Desc {
    /// A primitive (`u16`, `bool`, `i32`...) or a struct or union.
    Named(&'static str),
    Pointer {
        constant: bool,
    },
    Array(&'static str, u64),
}

/// What our declaration of a type is, in the manifest's terms.
pub(crate) trait Abi {
    fn desc() -> Desc;
}

macro_rules! named {
    ($($ty:ty => $name:literal),+ $(,)?) => {
        $(impl Abi for $ty { fn desc() -> Desc { Desc::Named($name) } })+
    };
}
// `c_int` is `i32`; the C enums are `i32`-backed (and checked as such).
named! {
    u8 => "u8", u16 => "u16", u32 => "u32", u64 => "u64", i8 => "i8", i32 => "i32", f32 => "f32", bool => "bool",
    usize => "u64", isize => "i64",
    GhosttyColorRgb => "GhosttyColorRgb", GhosttyGridRef => "GhosttyGridRef",
    GhosttyPointValue => "GhosttyPointValue", GhosttyPointCoordinate => "GhosttyPointCoordinate",
    GhosttyFormatterScreenExtra => "GhosttyFormatterScreenExtra",
    GhosttyFormatterTerminalExtra => "GhosttyFormatterTerminalExtra",
    GhosttyStyleColor => "GhosttyStyleColor", GhosttyStyleColorValue => "GhosttyStyleColorValue",
    GhosttyTerminalScrollViewportValue => "GhosttyTerminalScrollViewportValue",
    GhosttyString => "GhosttyString",
}
impl<T> Abi for *const T {
    fn desc() -> Desc {
        Desc::Pointer { constant: true }
    }
}
impl<T> Abi for *mut T {
    fn desc() -> Desc {
        Desc::Pointer { constant: false }
    }
}
impl Abi for Option<ClipboardWriteReplyFn> {
    fn desc() -> Desc {
        Desc::Pointer { constant: true }
    }
}
impl<T: Abi, const N: usize> Abi for [T; N] {
    fn desc() -> Desc {
        match T::desc() {
            Desc::Named(elem) => Desc::Array(elem, N as u64),
            other => panic!("an array of {other:?}"),
        }
    }
}

/// One field of ours: name, offset, size and type.
pub(crate) struct Field {
    name: &'static str,
    offset: usize,
    size: usize,
    desc: Desc,
}

pub(crate) fn field<T, F: Abi>(name: &'static str, offset: usize, _: fn(&T) -> &F) -> Field {
    Field { name: name.trim_start_matches("r#"), offset, size: size_of::<F>(), desc: F::desc() }
}

/// Each listed field of struct `$ty`.
macro_rules! fields {
    ($ty:ty: $($field:ident),+) => {
        &[$(field::<$ty, _>(stringify!($field), offset_of!($ty, $field), |s| &s.$field)),+]
    };
}

/// Each listed field of union `$ty` (all at offset 0).
macro_rules! union_fields {
    ($ty:ty: $($field:ident),+) => {
        // SAFETY: only the field's type is used; nothing is read.
        &[$(field::<$ty, _>(stringify!($field), 0, |s| unsafe { &s.$field })),+]
    };
}

/// A manifest type name with aliases and enums resolved to what they
/// are made of.
fn resolve(m: &Value, name: &str) -> String {
    let ty = &m["types"][name];
    match ty["kind"].as_str() {
        Some("alias") => resolve(m, ty["type"].as_str().unwrap_or_default()),
        Some("enum") => ty["underlying"].as_str().unwrap_or_default().to_string(),
        _ => name.to_string(),
    }
}

fn their_desc(m: &Value, f: &Value) -> (String, Option<bool>, Option<u64>) {
    match f["type"].as_str() {
        Some("pointer") => ("pointer".into(), f["const"].as_bool(), None),
        Some("array") => (resolve(m, f["elem"].as_str().unwrap_or_default()), None, f["count"].as_u64()),
        Some(t) => (resolve(m, t), None, None),
        None => (String::new(), None, None),
    }
}

fn our_desc(d: &Desc) -> (String, Option<bool>, Option<u64>) {
    match d {
        Desc::Named(n) => ((*n).to_string(), None, None),
        Desc::Pointer { constant } => ("pointer".into(), Some(*constant), None),
        Desc::Array(elem, n) => ((*elem).to_string(), None, Some(*n)),
    }
}

/// Size, and every field: the same names (none missing, none extra) at
/// the same offsets, with the same sizes and types.
#[track_caller]
fn check_struct(m: &Value, name: &str, size: usize, fields: &[Field]) {
    let ty = &m["types"][name];
    assert_eq!(ty["size"].as_u64(), Some(size as u64), "size of {name}: {ty}");
    let mut theirs: Vec<&str> = ty["fields"].as_object().expect("fields").keys().map(String::as_str).collect();
    let mut ours: Vec<&str> = fields.iter().map(|f| f.name).collect();
    theirs.sort_unstable();
    ours.sort_unstable();
    assert_eq!(ours, theirs, "fields of {name}");
    for f in fields {
        let t = &ty["fields"][f.name];
        assert_eq!(t["offset"].as_u64(), Some(f.offset as u64), "offset of {name}.{}: {t}", f.name);
        assert_eq!(t["size"].as_u64(), Some(f.size as u64), "size of {name}.{}: {t}", f.name);
        assert_eq!(our_desc(&f.desc), their_desc(m, t), "type of {name}.{}: {t}", f.name);
    }
}

/// A union: as a struct, every field at offset 0.
#[track_caller]
fn check_union(m: &Value, name: &str, size: usize, fields: &[Field]) {
    check_struct(m, name, size, fields);
}

#[track_caller]
pub(crate) fn check_enum(m: &Value, name: &str, values: &[(&str, c_int)]) {
    let ty = &m["types"][name];
    for &(key, value) in values {
        assert_eq!(ty["values"][key].as_i64(), Some(i64::from(value)), "{name}::{key}: {ty}");
    }
}

#[test]
fn the_declarations_match_the_linked_library() {
    let m = manifest();
    check_struct(&m, "GhosttyString", size_of::<GhosttyString>(), fields!(GhosttyString: ptr, len));
    check_struct(&m, "GhosttyColorRgb", size_of::<GhosttyColorRgb>(), fields!(GhosttyColorRgb: r, g, b));
    check_struct(
        &m,
        "GhosttyClipboardContent",
        size_of::<GhosttyClipboardContent>(),
        fields!(GhosttyClipboardContent: mime, data),
    );
    check_struct(
        &m,
        "GhosttyClipboardWriteReply",
        size_of::<GhosttyClipboardWriteReply>(),
        fields!(GhosttyClipboardWriteReply: size, result, remember),
    );
    check_struct(
        &m,
        "GhosttyClipboardWrite",
        size_of::<GhosttyClipboardWrite>(),
        fields!(GhosttyClipboardWrite: size, location, contents, contents_len, name, granted, can_remember, ctx, reply),
    );
    check_enum(&m, "GhosttyTerminalOption", &[("CLIPBOARD_WRITE", OPT_CLIPBOARD_WRITE)]);
    check_enum(
        &m,
        "GhosttyTerminalOption",
        &[
            ("WRITE_PTY", OPT_WRITE_PTY),
            ("XTVERSION", OPT_XTVERSION),
            ("SIZE", OPT_SIZE),
            ("COLOR_SCHEME", OPT_COLOR_SCHEME),
            ("GLYPH_PROTOCOL", OPT_GLYPH_PROTOCOL),
        ],
    );
    check_enum(&m, "GhosttyColorScheme", &[("LIGHT", COLOR_SCHEME_LIGHT), ("DARK", COLOR_SCHEME_DARK)]);
    check_enum(&m, "GhosttyTerminalOption", &[("PROGRAM_STATUS", OPT_PROGRAM_STATUS)]);
    check_enum(&m, "GhosttyTerminalOption", &[("DESKTOP_NOTIFICATION", OPT_DESKTOP_NOTIFICATION)]);
    check_struct(
        &m,
        "GhosttyTerminalDesktopNotification",
        size_of::<GhosttyTerminalDesktopNotification>(),
        fields!(GhosttyTerminalDesktopNotification: size, title, body),
    );
    check_enum(
        &m,
        "GhosttyProgramStatusState",
        &[
            ("IDLE", PROGRAM_STATUS_IDLE),
            ("WORKING", PROGRAM_STATUS_WORKING),
            ("DONE", PROGRAM_STATUS_DONE),
            ("BLOCKED", PROGRAM_STATUS_BLOCKED),
            ("ERROR", PROGRAM_STATUS_ERROR),
            ("CLEAR", PROGRAM_STATUS_CLEAR),
        ],
    );
    check_enum(
        &m,
        "GhosttyProgramStatusKind",
        &[
            ("NONE", PROGRAM_STATUS_KIND_NONE),
            ("PERMISSION", PROGRAM_STATUS_KIND_PERMISSION),
            ("QUESTION", PROGRAM_STATUS_KIND_QUESTION),
            ("AUTH", PROGRAM_STATUS_KIND_AUTH),
        ],
    );
    check_struct(
        &m,
        "GhosttyTerminalProgramStatus",
        size_of::<GhosttyTerminalProgramStatus>(),
        fields!(GhosttyTerminalProgramStatus: size, state, kind, progress, id, app, title, message),
    );
    check_struct(
        &m,
        "GhosttySizeReportSize",
        size_of::<GhosttySizeReportSize>(),
        fields!(GhosttySizeReportSize: rows, columns, cell_width, cell_height),
    );
    check_enum(&m, "GhosttyClipboardLocation", &[("STANDARD", CLIPBOARD_LOCATION_STANDARD)]);
    check_enum(
        &m,
        "GhosttyClipboardWriteResult",
        &[
            ("SUCCESS", CLIPBOARD_WRITE_SUCCESS),
            ("DENIED", CLIPBOARD_WRITE_DENIED),
            ("UNSUPPORTED", CLIPBOARD_WRITE_UNSUPPORTED),
        ],
    );
    check_struct(
        &m,
        "GhosttyTerminalModeConfig",
        size_of::<GhosttyTerminalModeConfig>(),
        fields!(GhosttyTerminalModeConfig: mode, value),
    );
    check_struct(
        &m,
        "GhosttyPointCoordinate",
        size_of::<GhosttyPointCoordinate>(),
        fields!(GhosttyPointCoordinate: x, y),
    );
    check_struct(&m, "GhosttyPoint", size_of::<GhosttyPoint>(), fields!(GhosttyPoint: tag, value));
    check_struct(&m, "GhosttyGridRef", size_of::<GhosttyGridRef>(), fields!(GhosttyGridRef: size, node, x, y));
    check_struct(
        &m,
        "GhosttySelection",
        size_of::<GhosttySelection>(),
        fields!(GhosttySelection: size, start, end, rectangle),
    );
    check_struct(
        &m,
        "GhosttyFormatterScreenExtra",
        size_of::<GhosttyFormatterScreenExtra>(),
        fields!(GhosttyFormatterScreenExtra: size, cursor, style, hyperlink, protection, kitty_keyboard, charsets),
    );
    check_struct(
        &m,
        "GhosttyFormatterTerminalExtra",
        size_of::<GhosttyFormatterTerminalExtra>(),
        fields!(GhosttyFormatterTerminalExtra: size, palette, modes, scrolling_region, tabstops, pwd, keyboard, screen),
    );
    check_struct(
        &m,
        "GhosttyFormatterTerminalOptions",
        size_of::<GhosttyFormatterTerminalOptions>(),
        fields!(GhosttyFormatterTerminalOptions: size, emit, unwrap, trim, extra, selection),
    );

    check_enum(
        &m,
        "GhosttyResult",
        &[
            ("SUCCESS", SUCCESS),
            ("OUT_OF_MEMORY", OUT_OF_MEMORY),
            ("INVALID_VALUE", INVALID_VALUE),
            ("OUT_OF_SPACE", OUT_OF_SPACE),
            ("NO_VALUE", NO_VALUE),
        ],
    );
    check_enum(&m, "GhosttyPointTag", &[("ACTIVE", POINT_TAG_ACTIVE), ("HISTORY", POINT_TAG_HISTORY)]);
    check_enum(&m, "GhosttyFormatterFormat", &[("PLAIN", FORMAT_PLAIN), ("VT", FORMAT_VT)]);
    check_enum(&m, "GhosttyTerminalScreen", &[("ALTERNATE", SCREEN_ALTERNATE)]);
    check_enum(
        &m,
        "GhosttyTerminalOption",
        &[
            ("USERDATA", OPT_USERDATA),
            ("BELL", OPT_BELL),
            ("TITLE_CHANGED", OPT_TITLE_CHANGED),
            ("PWD_CHANGED", OPT_PWD_CHANGED),
            ("SCROLLBACK_MAX_BYTES", OPT_SCROLLBACK_MAX_BYTES),
            ("SCROLLBACK_MAX_LINES", OPT_SCROLLBACK_MAX_LINES),
            ("CONTINUATION_MAX_BYTES", OPT_CONTINUATION_MAX_BYTES),
            ("MODE", OPT_MODE),
            ("CLIPBOARD_READ", OPT_CLIPBOARD_READ),
        ],
    );
    check_enum(
        &m,
        "GhosttyTerminalData",
        &[
            ("COLS", DATA_COLS),
            ("ROWS", DATA_ROWS),
            ("CURSOR_X", DATA_CURSOR_X),
            ("CURSOR_Y", DATA_CURSOR_Y),
            ("CURSOR_PENDING_WRAP", DATA_CURSOR_PENDING_WRAP),
            ("ACTIVE_SCREEN", DATA_ACTIVE_SCREEN),
            ("CURSOR_VISIBLE", DATA_CURSOR_VISIBLE),
            ("KITTY_KEYBOARD_FLAGS", DATA_KITTY_KEYBOARD_FLAGS),
            ("TITLE", DATA_TITLE),
            ("PWD", DATA_PWD),
            ("SCROLLBACK_ROWS", DATA_SCROLLBACK_ROWS),
            ("COLOR_FOREGROUND", DATA_COLOR_FOREGROUND),
            ("COLOR_BACKGROUND", DATA_COLOR_BACKGROUND),
            ("COLOR_CURSOR", DATA_COLOR_CURSOR),
            ("COLOR_PALETTE", DATA_COLOR_PALETTE),
            ("COLOR_FOREGROUND_DEFAULT", DATA_COLOR_FOREGROUND_DEFAULT),
            ("COLOR_BACKGROUND_DEFAULT", DATA_COLOR_BACKGROUND_DEFAULT),
            ("COLOR_CURSOR_DEFAULT", DATA_COLOR_CURSOR_DEFAULT),
            ("COLOR_PALETTE_DEFAULT", DATA_COLOR_PALETTE_DEFAULT),
            ("MODE", DATA_MODE),
            ("VT_GROUND", DATA_VT_GROUND),
        ],
    );
    check_enum(
        &m,
        "GhosttySnapshotDecoderOption",
        &[
            ("MAX_CONTINUATION_BYTES", SNAPSHOT_OPT_MAX_CONTINUATION_BYTES),
            ("RETAIN_CONTINUATION", SNAPSHOT_OPT_RETAIN_CONTINUATION),
            ("COMPRESS_HISTORY", SNAPSHOT_OPT_COMPRESS_HISTORY),
        ],
    );
    check_enum(
        &m,
        "GhosttyRenderStateData",
        &[("CURSOR_VISUAL_STYLE", RENDER_DATA_CURSOR_VISUAL_STYLE), ("CURSOR_BLINKING", RENDER_DATA_CURSOR_BLINKING)],
    );
    check_enum(
        &m,
        "GhosttyRenderStateCursorVisualStyle",
        &[
            ("BAR", CURSOR_BAR),
            ("BLOCK", CURSOR_BLOCK),
            ("UNDERLINE", CURSOR_UNDERLINE),
            ("BLOCK_HOLLOW", CURSOR_BLOCK_HOLLOW),
        ],
    );
    check_enum(
        &m,
        "GhosttyTerminalCursorStyle",
        &[
            ("BAR", TERMINAL_CURSOR_BAR),
            ("BLOCK", TERMINAL_CURSOR_BLOCK),
            ("UNDERLINE", TERMINAL_CURSOR_UNDERLINE),
            ("BLOCK_HOLLOW", TERMINAL_CURSOR_BLOCK_HOLLOW),
        ],
    );
    assert_eq!(mode(1049, false), 1049);
    assert_eq!(mode(4, true), 4 | 0x8000);
}

/// The declarations the app's additions use (render state, selection,
/// viewport, encoders): every struct field, every enum value we name.
#[test]
fn the_app_declarations_match_the_linked_library() {
    let m = manifest();
    check_struct(&m, "GhosttyBuffer", size_of::<GhosttyBuffer>(), fields!(GhosttyBuffer: ptr, cap, len));
    check_struct(
        &m,
        "GhosttyRenderStateRowId",
        size_of::<GhosttyRenderStateRowId>(),
        fields!(GhosttyRenderStateRowId: bits),
    );
    check_struct(
        &m,
        "GhosttyRenderStateRowSelection",
        size_of::<GhosttyRenderStateRowSelection>(),
        fields!(GhosttyRenderStateRowSelection: size, start_x, end_x),
    );
    check_struct(
        &m,
        "GhosttyRenderStateCursor",
        size_of::<GhosttyRenderStateCursor>(),
        fields!(GhosttyRenderStateCursor: size, viewport_has_value, viewport_x, viewport_y, wide_tail, visible,
            blinking, password_input, visual_style),
    );
    check_struct(
        &m,
        "GhosttyRenderStateColors",
        size_of::<GhosttyRenderStateColors>(),
        fields!(GhosttyRenderStateColors: size, background, foreground, cursor, cursor_has_value, palette),
    );
    check_union(
        &m,
        "GhosttyStyleColorValue",
        size_of::<GhosttyStyleColorValue>(),
        union_fields!(GhosttyStyleColorValue: palette, rgb, _padding),
    );
    check_union(
        &m,
        "GhosttyPointValue",
        size_of::<GhosttyPointValue>(),
        union_fields!(GhosttyPointValue: coordinate, _padding),
    );
    check_struct(&m, "GhosttyStyleColor", size_of::<GhosttyStyleColor>(), fields!(GhosttyStyleColor: tag, value));
    check_struct(
        &m,
        "GhosttyStyle",
        size_of::<GhosttyStyle>(),
        fields!(GhosttyStyle: size, fg_color, bg_color, underline_color, bold, italic, faint, blink, inverse,
            invisible, strikethrough, overline, underline),
    );
    check_struct(
        &m,
        "GhosttyTerminalScrollbar",
        size_of::<GhosttyTerminalScrollbar>(),
        fields!(GhosttyTerminalScrollbar: total, offset, len),
    );
    check_union(
        &m,
        "GhosttyTerminalScrollViewportValue",
        size_of::<GhosttyTerminalScrollViewportValue>(),
        union_fields!(GhosttyTerminalScrollViewportValue: delta, row, delta_prompt, _padding),
    );
    check_struct(
        &m,
        "GhosttyTerminalScrollViewport",
        size_of::<GhosttyTerminalScrollViewport>(),
        fields!(GhosttyTerminalScrollViewport: tag, value),
    );
    check_struct(
        &m,
        "GhosttyTerminalSelectWordOptions",
        size_of::<GhosttyTerminalSelectWordOptions>(),
        fields!(GhosttyTerminalSelectWordOptions: size, r#ref, boundary_codepoints, boundary_codepoints_len),
    );
    check_struct(
        &m,
        "GhosttyTerminalSelectLineOptions",
        size_of::<GhosttyTerminalSelectLineOptions>(),
        fields!(GhosttyTerminalSelectLineOptions: size, r#ref, whitespace, whitespace_len,
            semantic_prompt_boundary),
    );
    check_struct(
        &m,
        "GhosttyTerminalSelectionFormatOptions",
        size_of::<GhosttyTerminalSelectionFormatOptions>(),
        fields!(GhosttyTerminalSelectionFormatOptions: size, emit, unwrap, trim, selection),
    );
    check_struct(
        &m,
        "GhosttyMouseEncoderSize",
        size_of::<GhosttyMouseEncoderSize>(),
        fields!(GhosttyMouseEncoderSize: size, screen_width, screen_height, cell_width, cell_height, padding_top,
            padding_bottom, padding_right, padding_left),
    );
    check_struct(&m, "GhosttyMousePosition", size_of::<GhosttyMousePosition>(), fields!(GhosttyMousePosition: x, y));
    for (name, size) in [("GhosttyCell", 8), ("GhosttyRow", 8), ("GhosttyMods", 2)] {
        assert_eq!(m["types"][name]["size"].as_u64(), Some(size), "size of {name}");
    }
    assert_eq!(size_of::<GhosttyCell>(), 8);
    assert_eq!(size_of::<GhosttyRow>(), 8);
    assert_eq!(size_of::<GhosttyMods>(), 2);

    check_enum(
        &m,
        "GhosttyTerminalOption",
        &[
            ("COLOR_FOREGROUND", OPT_COLOR_FOREGROUND),
            ("COLOR_BACKGROUND", OPT_COLOR_BACKGROUND),
            ("COLOR_CURSOR", OPT_COLOR_CURSOR),
            ("COLOR_PALETTE", OPT_COLOR_PALETTE),
            ("SELECTION", OPT_SELECTION),
            ("DEFAULT_CURSOR_STYLE", OPT_DEFAULT_CURSOR_STYLE),
            ("DEFAULT_CURSOR_BLINK", OPT_DEFAULT_CURSOR_BLINK),
            ("RENDER_HOLD", OPT_RENDER_HOLD),
        ],
    );
    check_enum(
        &m,
        "GhosttyTerminalData",
        &[
            ("SCROLLBAR", DATA_SCROLLBAR),
            ("MOUSE_TRACKING", DATA_MOUSE_TRACKING),
            ("SELECTION", DATA_SELECTION),
            ("VIEWPORT_ACTIVE", DATA_VIEWPORT_ACTIVE),
        ],
    );
    check_enum(&m, "GhosttyPointTag", &[("VIEWPORT", POINT_TAG_VIEWPORT)]);
    check_enum(
        &m,
        "GhosttyTerminalScrollViewportTag",
        &[
            ("TOP", SCROLL_VIEWPORT_TOP),
            ("BOTTOM", SCROLL_VIEWPORT_BOTTOM),
            ("DELTA", SCROLL_VIEWPORT_DELTA),
            ("DELTA_PROMPT", SCROLL_VIEWPORT_DELTA_PROMPT),
        ],
    );
    check_enum(
        &m,
        "GhosttyRenderStateDirty",
        &[("FALSE", RENDER_DIRTY_FALSE), ("PARTIAL", RENDER_DIRTY_PARTIAL), ("FULL", RENDER_DIRTY_FULL)],
    );
    check_enum(
        &m,
        "GhosttyRenderStateData",
        &[
            ("COLS", RENDER_DATA_COLS),
            ("ROWS", RENDER_DATA_ROWS),
            ("DIRTY", RENDER_DATA_DIRTY),
            ("ROW_ITERATOR", RENDER_DATA_ROW_ITERATOR),
            ("CURSOR", RENDER_DATA_CURSOR),
            ("COLORS", RENDER_DATA_COLORS),
        ],
    );
    check_enum(&m, "GhosttyRenderStateOption", &[("DIRTY", RENDER_OPTION_DIRTY)]);
    check_enum(
        &m,
        "GhosttyRenderStateRowData",
        &[
            ("DIRTY", ROW_DATA_DIRTY),
            ("RAW", ROW_DATA_RAW),
            ("CELLS", ROW_DATA_CELLS),
            ("SELECTION", ROW_DATA_SELECTION),
            ("ID", ROW_DATA_ID),
        ],
    );
    check_enum(
        &m,
        "GhosttyRenderStateRowCellsData",
        &[
            ("RAW", CELLS_DATA_RAW),
            ("STYLE", CELLS_DATA_STYLE),
            ("BG_COLOR", CELLS_DATA_BG_COLOR),
            ("FG_COLOR", CELLS_DATA_FG_COLOR),
            ("SELECTED", CELLS_DATA_SELECTED),
            ("HAS_STYLING", CELLS_DATA_HAS_STYLING),
            ("GRAPHEMES_UTF8", CELLS_DATA_GRAPHEMES_UTF8),
        ],
    );
    check_enum(
        &m,
        "GhosttyCellData",
        &[("CONTENT_TAG", CELL_DATA_CONTENT_TAG), ("WIDE", CELL_DATA_WIDE), ("HAS_HYPERLINK", CELL_DATA_HAS_HYPERLINK)],
    );
    check_enum(
        &m,
        "GhosttyCellContentTag",
        &[("BG_COLOR_PALETTE", CELL_CONTENT_BG_COLOR_PALETTE), ("BG_COLOR_RGB", CELL_CONTENT_BG_COLOR_RGB)],
    );
    check_enum(
        &m,
        "GhosttyCellWide",
        &[
            ("NARROW", CELL_WIDE_NARROW),
            ("WIDE", CELL_WIDE_WIDE),
            ("SPACER_TAIL", CELL_WIDE_SPACER_TAIL),
            ("SPACER_HEAD", CELL_WIDE_SPACER_HEAD),
        ],
    );
    check_enum(&m, "GhosttyRowData", &[("WRAP", ROW_WRAP)]);
    check_enum(
        &m,
        "GhosttyStyleColorTag",
        &[("NONE", STYLE_COLOR_NONE), ("PALETTE", STYLE_COLOR_PALETTE), ("RGB", STYLE_COLOR_RGB)],
    );
    check_enum(
        &m,
        "GhosttySgrUnderline",
        &[
            ("NONE", UNDERLINE_NONE),
            ("SINGLE", UNDERLINE_SINGLE),
            ("DOUBLE", UNDERLINE_DOUBLE),
            ("CURLY", UNDERLINE_CURLY),
            ("DOTTED", UNDERLINE_DOTTED),
            ("DASHED", UNDERLINE_DASHED),
        ],
    );
    check_enum(
        &m,
        "GhosttyKeyAction",
        &[("RELEASE", KEY_ACTION_RELEASE), ("PRESS", KEY_ACTION_PRESS), ("REPEAT", KEY_ACTION_REPEAT)],
    );
    check_enum(
        &m,
        "GhosttyOptionAsAlt",
        &[
            ("FALSE", OPTION_AS_ALT_FALSE),
            ("TRUE", OPTION_AS_ALT_TRUE),
            ("LEFT", OPTION_AS_ALT_LEFT),
            ("RIGHT", OPTION_AS_ALT_RIGHT),
        ],
    );
    check_enum(
        &m,
        "GhosttyKeyEncoderOption",
        &[
            ("CURSOR_KEY_APPLICATION", KEY_OPT_CURSOR_KEY_APPLICATION),
            ("KEYPAD_KEY_APPLICATION", KEY_OPT_KEYPAD_KEY_APPLICATION),
            ("IGNORE_KEYPAD_WITH_NUMLOCK", KEY_OPT_IGNORE_KEYPAD_WITH_NUMLOCK),
            ("ALT_ESC_PREFIX", KEY_OPT_ALT_ESC_PREFIX),
            ("MODIFY_OTHER_KEYS_STATE_2", KEY_OPT_MODIFY_OTHER_KEYS_STATE_2),
            ("KITTY_FLAGS", KEY_OPT_KITTY_FLAGS),
            ("MACOS_OPTION_AS_ALT", KEY_OPT_MACOS_OPTION_AS_ALT),
            ("BACKARROW_KEY_MODE", KEY_OPT_BACKARROW_KEY_MODE),
        ],
    );
    check_enum(
        &m,
        "GhosttyMouseAction",
        &[("PRESS", MOUSE_ACTION_PRESS), ("RELEASE", MOUSE_ACTION_RELEASE), ("MOTION", MOUSE_ACTION_MOTION)],
    );
    check_enum(
        &m,
        "GhosttyMouseTrackingMode",
        &[
            ("NONE", MOUSE_TRACKING_NONE),
            ("X10", MOUSE_TRACKING_X10),
            ("NORMAL", MOUSE_TRACKING_NORMAL),
            ("BUTTON", MOUSE_TRACKING_BUTTON),
            ("ANY", MOUSE_TRACKING_ANY),
        ],
    );
    check_enum(
        &m,
        "GhosttyMouseFormat",
        &[
            ("X10", MOUSE_FORMAT_X10),
            ("UTF8", MOUSE_FORMAT_UTF8),
            ("SGR", MOUSE_FORMAT_SGR),
            ("URXVT", MOUSE_FORMAT_URXVT),
            ("SGR_PIXELS", MOUSE_FORMAT_SGR_PIXELS),
        ],
    );
    check_enum(
        &m,
        "GhosttyMouseEncoderOption",
        &[
            ("EVENT", MOUSE_OPT_EVENT),
            ("FORMAT", MOUSE_OPT_FORMAT),
            ("SIZE", MOUSE_OPT_SIZE),
            ("ANY_BUTTON_PRESSED", MOUSE_OPT_ANY_BUTTON_PRESSED),
            ("TRACK_LAST_CELL", MOUSE_OPT_TRACK_LAST_CELL),
        ],
    );
    check_enum(&m, "GhosttyFocusEvent", &[("GAINED", FOCUS_GAINED), ("LOST", FOCUS_LOST)]);
    assert_eq!(MODE_SYNC_OUTPUT, 2026);
}

/// `#define NAME (1 << N)` values from a header the linked library was
/// installed with: the manifest leaves them out.
pub(crate) fn header_bits(header: &str) -> std::collections::HashMap<String, u64> {
    let path = format!("{}/ghostty/vt/{header}", env!("YORI_VT_INCLUDE"));
    let text = std::fs::read_to_string(&path).expect("the linked library's header");
    text.lines()
        .filter_map(|line| {
            let rest = line.strip_prefix("#define ")?;
            let (name, value) = rest.split_once(char::is_whitespace)?;
            let shift = value.trim().strip_prefix("(1 << ")?.strip_suffix(')')?;
            Some((name.to_string(), 1u64 << shift.trim().parse::<u32>().ok()?))
        })
        .collect()
}

#[test]
fn the_modifier_bits_match_the_header() {
    let bits = header_bits("key/event.h");
    let ours = [
        ("GHOSTTY_MODS_SHIFT", MODS_SHIFT),
        ("GHOSTTY_MODS_CTRL", MODS_CTRL),
        ("GHOSTTY_MODS_ALT", MODS_ALT),
        ("GHOSTTY_MODS_SUPER", MODS_SUPER),
        ("GHOSTTY_MODS_CAPS_LOCK", MODS_CAPS_LOCK),
        ("GHOSTTY_MODS_NUM_LOCK", MODS_NUM_LOCK),
        ("GHOSTTY_MODS_SHIFT_SIDE", MODS_SHIFT_SIDE),
        ("GHOSTTY_MODS_CTRL_SIDE", MODS_CTRL_SIDE),
        ("GHOSTTY_MODS_ALT_SIDE", MODS_ALT_SIDE),
        ("GHOSTTY_MODS_SUPER_SIDE", MODS_SUPER_SIDE),
    ];
    let named = bits.keys().filter(|k| k.starts_with("GHOSTTY_MODS_")).count();
    assert_eq!(named, ours.len(), "the header's modifier bits: {bits:?}");
    for (name, value) in ours {
        assert_eq!(bits.get(name), Some(&u64::from(value)), "{name}");
    }
}
