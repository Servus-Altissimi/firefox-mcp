use std::{path::Path, time::Duration};

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::{
    Bidi,
    driver::{Driver, Element, TIMEOUT},
    keys,
    value::to_local,
};

const MAX_TYPE_CHARS: usize = 10_000;
const DRAG_STEPS: usize = 10;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Button {
    #[default]
    Left,
    Middle,
    Right,
}

impl Button {
    fn code(self) -> u8 {
        match self {
            Button::Left => 0,
            Button::Middle => 1,
            Button::Right => 2,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Modifier {
    Shift,
    Control,
    Alt,
    Meta,
}

impl Modifier {
    fn key(self) -> &'static str {
        match self {
            Modifier::Shift => "\u{E008}",
            Modifier::Control => "\u{E009}",
            Modifier::Alt => "\u{E00A}",
            Modifier::Meta => "\u{E03D}",
        }
    }
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ClickArgs {
    /// Element to click, from snapshot or find.
    #[serde(rename = "ref")]
    pub element: Option<String>,
    /// Instead of ref: viewport CSS pixel coordinates, in `tab`.
    pub x: Option<f64>,
    pub y: Option<f64>,
    pub tab: Option<String>,
    #[serde(default)]
    pub button: Button,
    /// 1 click, 2 double click, 3 triple click. Default 1.
    pub count: Option<u8>,
    /// Keys held during the click.
    #[serde(default)]
    pub modifiers: Vec<Modifier>,
    /// Click even if another element covers the target's centre.
    #[serde(default)]
    pub force: bool,
}

#[derive(Debug, Serialize, JsonSchema)]
pub struct Clicked {
    /// A dialog this opened; the page is blocked until it is handled with `dialog`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub dialog: Option<String>,
    pub tab: String,
    /// The viewport point clicked.
    pub x: i64,
    pub y: i64,
    /// What covered the target when force was used.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub covered_by: Option<String>,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct TypeArgs {
    /// Field to click into first; omit to type into whatever has focus.
    #[serde(rename = "ref")]
    pub element: Option<String>,
    pub tab: Option<String>,
    /// Text to type, at most 10000 characters. "\n" presses Enter, "\t" Tab.
    pub text: String,
    /// Select all and delete before typing.
    #[serde(default)]
    pub clear: bool,
    /// Press Enter after typing.
    #[serde(default)]
    pub submit: bool,
}

#[derive(Debug, Serialize, JsonSchema)]
pub struct Typed {
    /// A dialog this opened; the page is blocked until it is handled with `dialog`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub dialog: Option<String>,
    pub tab: String,
    /// The field's value afterwards (passwords masked), when a ref was given.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub value: Option<String>,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct PressArgs {
    /// Chords pressed in order, e.g. ["Control+a", "Backspace", "Enter"]. Names: Enter, Tab, Escape,
    /// Backspace, Delete, Space, ArrowUp/Down/Left/Right, Home, End, PageUp, PageDown, F1-F12,
    /// Shift, Control, Alt, Meta, or any single character.
    pub keys: Vec<String>,
    /// Focus this element first.
    #[serde(rename = "ref")]
    pub element: Option<String>,
    pub tab: Option<String>,
}

#[derive(Debug, Serialize, JsonSchema)]
pub struct Pressed {
    /// A dialog this opened; the page is blocked until it is handled with `dialog`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub dialog: Option<String>,
    pub tab: String,
    pub keys: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum MouseAction {
    /// Move the pointer there (hover).
    Move,
    /// Press the button there and keep it down.
    Down,
    /// Release the button there.
    Up,
    /// Press at the start, move to the `to_` target, release.
    Drag,
    /// Scroll by dx/dy with the wheel over the point.
    Wheel,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct MouseArgs {
    pub action: MouseAction,
    /// Target element; or x/y.
    #[serde(rename = "ref")]
    pub element: Option<String>,
    /// Viewport CSS pixels. Wheel defaults to the viewport centre.
    pub x: Option<f64>,
    pub y: Option<f64>,
    /// Drag destination element; or to_x/to_y.
    pub to_ref: Option<String>,
    pub to_x: Option<f64>,
    pub to_y: Option<f64>,
    /// Wheel scroll amount in CSS pixels; positive dy scrolls down.
    #[serde(default)]
    pub dx: i64,
    #[serde(default)]
    pub dy: i64,
    #[serde(default)]
    pub button: Button,
    pub tab: Option<String>,
}

#[derive(Debug, Serialize, JsonSchema)]
pub struct Moused {
    /// A dialog this opened; the page is blocked until it is handled with `dialog`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub dialog: Option<String>,
    pub tab: String,
    pub x: i64,
    pub y: i64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub to: Option<(i64, i64)>,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct FillArgs {
    /// Every field to set, 1 to 50, all in this one call.
    pub fields: Vec<Field>,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Field {
    #[serde(rename = "ref")]
    pub element: String,
    /// Text for an input, textarea or editable element; option value or label for a select.
    pub value: Option<String>,
    /// For a checkbox, radio or switch.
    pub checked: Option<bool>,
}

#[derive(Debug, Serialize, JsonSchema)]
pub struct Filled {
    #[serde(rename = "ref")]
    pub element: String,
    pub ok: bool,
    /// The field's value afterwards (passwords masked; checked state as "true"/"false").
    #[serde(skip_serializing_if = "Option::is_none")]
    pub value: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

#[derive(Debug, Serialize, JsonSchema)]
pub struct FillOutput {
    /// One entry per field, in input order.
    pub fields: Vec<Filled>,
    pub failed: usize,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct UploadArgs {
    /// A file input element.
    #[serde(rename = "ref")]
    pub element: String,
    /// Absolute paths of local files, 1 to 20.
    pub paths: Vec<String>,
}

#[derive(Debug, Serialize, JsonSchema)]
pub struct Uploaded {
    #[serde(rename = "ref")]
    pub element: String,
    pub files: Vec<String>,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ScrollArgs {
    pub tab: Option<String>,
    /// Scroll at most this many times. Clamped to 1..100. Default 20.
    pub max_passes: Option<usize>,
    /// Milliseconds to wait after each scroll for lazy content to load. Clamped to 50..5000. Default 500.
    pub pause_ms: Option<u64>,
}

#[derive(Debug, Serialize, JsonSchema)]
pub struct Scrolled {
    pub tab: String,
    /// How many scroll steps ran.
    pub passes: usize,
    /// The page's scroll height (CSS px) when it stopped.
    pub height: i64,
    /// True if the page stopped growing (all content loaded), false if it hit max_passes first.
    pub settled: bool,
}

/// A pointer source: move to (x, y), then `presses` down/up pairs.
fn pointer(x: i64, y: i64, button: Button, presses: usize) -> Vec<Value> {
    let mut actions = vec![json!({"type": "pointerMove", "x": x, "y": y, "origin": "viewport"})];
    for _ in 0..presses {
        actions.push(json!({"type": "pointerDown", "button": button.code()}));
        actions.push(json!({"type": "pointerUp", "button": button.code()}));
    }
    actions
}

/// Runs `pointer_actions` with `modifiers` held, lining the two sources up tick by tick.
fn with_modifiers(pointer_actions: Vec<Value>, modifiers: &[Modifier]) -> Vec<Value> {
    let pause = json!({"type": "pause"});
    let mut pointer_ticks = vec![pause.clone(); modifiers.len()];
    pointer_ticks.extend(pointer_actions.iter().cloned());
    pointer_ticks.extend(vec![pause.clone(); modifiers.len()]);
    let mut key_ticks: Vec<Value> = modifiers.iter().map(|m| json!({"type": "keyDown", "value": m.key()})).collect();
    key_ticks.extend(vec![pause; pointer_actions.len()]);
    key_ticks.extend(modifiers.iter().rev().map(|m| json!({"type": "keyUp", "value": m.key()})));
    let mut sources = vec![
        json!({"type": "pointer", "id": "mouse", "parameters": {"pointerType": "mouse"}, "actions": pointer_ticks}),
    ];
    if !modifiers.is_empty() {
        sources.push(json!({"type": "key", "id": "keyboard", "actions": key_ticks}));
    }
    sources
}

fn key_source(actions: Vec<Value>) -> Vec<Value> {
    vec![json!({"type": "key", "id": "keyboard", "actions": actions})]
}

fn point(x: Option<f64>, y: Option<f64>) -> Result<Option<(i64, i64)>, String> {
    match (x, y) {
        (Some(x), Some(y)) if x >= 0.0 && y >= 0.0 => Ok(Some((x as i64, y as i64))),
        (Some(_), Some(_)) => Err("x and y must not be negative".into()),
        (None, None) => Ok(None),
        _ => Err("pass both x and y".into()),
    }
}

impl<B: Bidi> Driver<B> {
    /// Scrolls the element into view and returns its centre and what covers it, if anything.
    async fn aim(&self, element: &Element) -> Result<(i64, i64, Option<String>), String> {
        let aim = self.run_json(&element.context, "aim", vec![element.arg()]).await?;
        if let Some(error) = aim["error"].as_str() {
            return Err(format!("{} {error}", element.handle));
        }
        let x = aim["x"].as_i64().ok_or("the page returned no click point")?;
        let y = aim["y"].as_i64().ok_or("the page returned no click point")?;
        Ok((x, y, aim["covered"].as_str().map(String::from)))
    }

    /// The point to act on: an element's centre (failing if covered unless `force`), or x/y in a tab.
    async fn target(
        &self,
        element: Option<&str>,
        xy: Option<(i64, i64)>,
        tab: Option<&str>,
        force: bool,
    ) -> Result<(String, i64, i64, Option<String>), String> {
        match (element, xy) {
            (Some(handle), None) => {
                let element = self.element(handle)?;
                let (x, y, covered) = self.aim(&element).await?;
                if let Some(cover) = &covered
                    && !force
                {
                    return Err(format!(
                        "{handle} is covered by `{cover}` at ({x}, {y}); deal with that first (close a popup, scroll), \
                         or pass force=true to act on that point anyway"
                    ));
                }
                Ok((element.context, x, y, covered))
            }
            (None, Some((x, y))) => Ok((self.tab(tab).await?, x, y, None)),
            (Some(_), Some(_)) => Err("pass ref or x/y, not both".into()),
            (None, None) => Err("pass ref, or x and y".into()),
        }
    }

    pub async fn click(&self, args: ClickArgs) -> Result<Clicked, String> {
        let count = args.count.unwrap_or(1);
        if !(1..=3).contains(&count) {
            return Err("count must be 1, 2 or 3".into());
        }
        let xy = point(args.x, args.y)?;
        let (context, x, y, covered_by) =
            self.target(args.element.as_deref(), xy, args.tab.as_deref(), args.force).await?;
        let actions = with_modifiers(pointer(x, y, args.button, count.into()), &args.modifiers);
        let dialog = self.perform(&context, actions).await?;
        Ok(Clicked { dialog, tab: self.tab_handle(&context), x, y, covered_by })
    }

    async fn left_click(&self, context: &str, x: i64, y: i64) -> Result<Option<String>, String> {
        self.perform(context, with_modifiers(pointer(x, y, Button::Left, 1), &[])).await
    }

    async fn script_focus(&self, element: &Element) -> Result<(), String> {
        self.call(&element.context, "(el) => el.focus()", vec![element.arg()], TIMEOUT).await.map(drop)
    }

    /// Focuses a field so trusted key presses land on it. A visible, uncovered field gets a real
    /// click, firing its focus and pointer listeners; a field behind an overlay (a cookie wall,
    /// a modal backdrop) is focused by script instead, so typing still reaches it rather than
    /// failing on the cover. Returns a dialog note if the click opened one.
    async fn focus(&self, element: &Element) -> Result<Option<String>, String> {
        let (x, y, covered) = self.aim(element).await?;
        if covered.is_none() {
            return self.left_click(&element.context, x, y).await;
        }
        self.script_focus(element).await?;
        Ok(None)
    }

    async fn retype(&self, context: &str, text: &str, clear: bool) -> Result<Option<String>, String> {
        let mut actions = Vec::new();
        if clear {
            actions.extend(keys::press(&[vec!["\u{E009}".into(), "a".into()], vec!["\u{E003}".into()]]));
        }
        actions.extend(keys::typing(text));
        if actions.is_empty() {
            return Ok(None);
        }
        self.perform(context, key_source(actions)).await
    }

    async fn value(&self, element: &Element) -> Result<Option<String>, String> {
        let value = self.run_json(&element.context, "value", vec![element.arg()]).await?;
        Ok(value.as_str().map(String::from))
    }

    pub async fn type_text(&self, args: TypeArgs) -> Result<Typed, String> {
        if args.text.chars().count() > MAX_TYPE_CHARS {
            return Err(format!("text is over {MAX_TYPE_CHARS} characters; split it"));
        }
        let element = args.element.as_deref().map(|h| self.element(h)).transpose()?;
        let (context, focused) = match &element {
            Some(element) => (element.context.clone(), self.focus(element).await?),
            None => (self.tab(args.tab.as_deref()).await?, None),
        };
        let tab = self.tab_handle(&context);
        if let Some(dialog) = focused {
            return Err(format!("clicking into the field opened a dialog, so nothing was typed: {dialog}"));
        }
        let mut dialog = self.retype(&context, &args.text, args.clear).await?;
        if args.submit && dialog.is_none() {
            dialog = self.perform(&context, key_source(keys::press(&[vec!["\u{E007}".into()]]))).await?;
        }
        let value = match &element {
            // Submitting may navigate away, taking the field with it.
            Some(element) if !args.submit && dialog.is_none() => self.value(element).await?,
            _ => None,
        };
        Ok(Typed { dialog, tab, value })
    }

    pub async fn press(&self, args: PressArgs) -> Result<Pressed, String> {
        if args.keys.is_empty() || args.keys.len() > 50 {
            return Err("keys takes 1 to 50 chords".into());
        }
        let chords = args.keys.iter().map(|k| keys::chord(k)).collect::<Result<Vec<_>, _>>()?;
        let context = match &args.element {
            Some(handle) => {
                let element = self.element(handle)?;
                self.script_focus(&element).await?;
                element.context
            }
            None => self.tab(args.tab.as_deref()).await?,
        };
        let dialog = self.perform(&context, key_source(keys::press(&chords))).await?;
        Ok(Pressed { dialog, tab: self.tab_handle(&context), keys: chords.len() })
    }

    pub async fn mouse(&self, args: MouseArgs) -> Result<Moused, String> {
        let xy = point(args.x, args.y)?;
        let to_xy = point(args.to_x, args.to_y)?;
        let code = args.button.code();
        if args.action == MouseAction::Wheel {
            let (context, x, y) = match (&args.element, xy) {
                (None, None) => {
                    let context = self.tab(args.tab.as_deref()).await?;
                    let page = self.run_json(&context, "metrics", vec![]).await?;
                    let half = |n: usize| page["viewport"][n].as_f64().unwrap_or(0.0) as i64 / 2;
                    (context, half(0), half(1))
                }
                _ => {
                    let (context, x, y, _) =
                        self.target(args.element.as_deref(), xy, args.tab.as_deref(), true).await?;
                    (context, x, y)
                }
            };
            let scroll =
                json!({"type": "scroll", "x": x, "y": y, "deltaX": args.dx, "deltaY": args.dy, "origin": "viewport"});
            let dialog =
                self.perform(&context, vec![json!({"type": "wheel", "id": "wheel", "actions": [scroll]})]).await?;
            return Ok(Moused { dialog, tab: self.tab_handle(&context), x, y, to: None });
        }
        let (context, x, y, _) = self.target(args.element.as_deref(), xy, args.tab.as_deref(), true).await?;
        let mut moves = vec![json!({"type": "pointerMove", "x": x, "y": y, "origin": "viewport"})];
        match args.action {
            MouseAction::Down => moves.push(json!({"type": "pointerDown", "button": code})),
            MouseAction::Up => moves.push(json!({"type": "pointerUp", "button": code})),
            MouseAction::Drag => moves.push(json!({"type": "pointerDown", "button": code})),
            _ => {}
        }
        let dialog = self.perform(&context, with_modifiers(moves, &[])).await?;
        if args.action != MouseAction::Drag || dialog.is_some() {
            return Ok(Moused { dialog, tab: self.tab_handle(&context), x, y, to: None });
        }
        // Aim the destination only now: scrolling it into view moves the source, which is already held.
        let target = self.target(args.to_ref.as_deref(), to_xy, Some(&self.tab_handle(&context)), true).await;
        let destination = match target {
            Ok((to_context, tx, ty, _)) if to_context == context => Ok((tx, ty)),
            Ok(_) => Err("drag source and target must be in the same tab or frame".to_string()),
            Err(e) => Err(format!("drag target: {e}")),
        };
        let (tx, ty) = match destination {
            Ok(point) => point,
            Err(e) => {
                let release = vec![json!({"type": "pointerUp", "button": code})];
                // Leave the button up even though the drag failed.
                let _ = self.perform(&context, with_modifiers(release, &[])).await;
                return Err(e);
            }
        };
        let mut path: Vec<Value> = (1..=DRAG_STEPS)
            .map(|i| {
                let step = |a: i64, b: i64| a + (b - a) * i as i64 / DRAG_STEPS as i64;
                json!({"type": "pointerMove", "x": step(x, tx), "y": step(y, ty), "origin": "viewport", "duration": 20})
            })
            .collect();
        path.push(json!({"type": "pointerUp", "button": code}));
        let dialog = self.perform(&context, with_modifiers(path, &[])).await?;
        Ok(Moused { dialog, tab: self.tab_handle(&context), x, y, to: Some((tx, ty)) })
    }

    pub async fn fill(&self, args: FillArgs) -> Result<FillOutput, String> {
        if args.fields.is_empty() || args.fields.len() > 50 {
            return Err("fields takes 1 to 50 entries".into());
        }
        let mut problems = Vec::new();
        for (i, field) in args.fields.iter().enumerate() {
            if let Err(e) = self.element(&field.element) {
                problems.push(format!("fields[{i}]: {e}"));
            }
            if field.value.is_some() == field.checked.is_some() {
                problems.push(format!("fields[{i}]: pass exactly one of value or checked"));
            }
        }
        if !problems.is_empty() {
            return Err(problems.join("; "));
        }
        let mut fields = Vec::new();
        for field in &args.fields {
            let filled = match self.fill_one(field).await {
                Ok(value) => Filled { element: field.element.clone(), ok: true, value, error: None },
                Err(e) => Filled { element: field.element.clone(), ok: false, value: None, error: Some(e) },
            };
            fields.push(filled);
        }
        let failed = fields.iter().filter(|f| !f.ok).count();
        Ok(FillOutput { fields, failed })
    }

    async fn fill_one(&self, field: &Field) -> Result<Option<String>, String> {
        let element = self.element(&field.element)?;
        let info = self.run_json(&element.context, "info", vec![element.arg()]).await?;
        let kind = info["kind"].as_str().unwrap_or_default();
        match (kind, &field.value, field.checked) {
            ("select", Some(value), _) => {
                let wanted = vec![element.arg(), to_local(&json!(value))];
                let chosen = self.run_json(&element.context, "choose", wanted).await?;
                match chosen["error"].as_str() {
                    Some(error) => Err(error.to_string()),
                    None => Ok(chosen["value"].as_str().map(String::from)),
                }
            }
            ("check", _, Some(wanted)) => {
                if info["checked"] != wanted {
                    let (context, x, y, _) = self.target(Some(&element.handle), None, None, false).await?;
                    if let Some(dialog) = self.left_click(&context, x, y).await? {
                        return Err(dialog);
                    }
                }
                let after = self.run_json(&element.context, "info", vec![element.arg()]).await?;
                if after["checked"] != wanted {
                    return Err(format!("clicked, but it is still {}", if wanted { "unchecked" } else { "checked" }));
                }
                Ok(Some(wanted.to_string()))
            }
            ("text", Some(value), _) => {
                if let Some(dialog) = self.focus(&element).await? {
                    return Err(dialog);
                }
                if let Some(dialog) = self.retype(&element.context, value, true).await? {
                    return Err(dialog);
                }
                self.value(&element).await
            }
            ("file", ..) => Err("a file input; use upload".into()),
            ("readonly", ..) => Err("the field is disabled or read-only".into()),
            ("gone", ..) => Err("the element is gone; take a new snapshot".into()),
            ("check", Some(_), None) => Err("a checkbox or radio; pass checked, not value".into()),
            (_, None, Some(_)) => Err("not a checkbox or radio; pass value".into()),
            _ => Err(format!("`{}` is not a form field; use click or type", info["line"].as_str().unwrap_or(kind))),
        }
    }

    pub async fn upload(&self, args: UploadArgs) -> Result<Uploaded, String> {
        if args.paths.is_empty() || args.paths.len() > 20 {
            return Err("paths takes 1 to 20 files".into());
        }
        for path in &args.paths {
            let p = Path::new(path);
            if !p.is_absolute() {
                return Err(format!("{path} is not an absolute path"));
            }
            if !p.is_file() {
                return Err(format!("{path} is not a readable file"));
            }
        }
        let element = self.element(&args.element)?;
        let info = self.run_json(&element.context, "info", vec![element.arg()]).await?;
        if info["kind"] != "file" {
            return Err(format!("{} is not a file input", args.element));
        }
        let params = json!({"context": element.context, "element": element.arg(), "files": args.paths});
        self.send("input.setFiles", params).await?;
        let files = args
            .paths
            .iter()
            .map(|p| Path::new(p).file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default())
            .collect();
        Ok(Uploaded { element: args.element, files })
    }

    pub async fn scroll(&self, args: ScrollArgs) -> Result<Scrolled, String> {
        let context = self.tab(args.tab.as_deref()).await?;
        let max_passes = args.max_passes.unwrap_or(20).clamp(1, 100);
        let pause = Duration::from_millis(args.pause_ms.unwrap_or(500).clamp(50, 5000));
        let mut last = -1i64;
        let mut passes = 0;
        let mut settled = false;
        loop {
            let height = self.run_json(&context, "scrollDown", vec![]).await?.as_i64().unwrap_or(0);
            passes += 1;
            // No growth since the last pause means the lazy content has all loaded.
            if passes > 1 && height <= last {
                settled = true;
                break;
            }
            last = height;
            if passes >= max_passes {
                break;
            }
            tokio::time::sleep(pause).await;
        }
        Ok(Scrolled { tab: self.tab_handle(&context), passes, height: last, settled })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn modifier_ticks_line_up() {
        let sources = with_modifiers(pointer(5, 6, Button::Left, 1), &[Modifier::Control, Modifier::Shift]);
        let pointer_len = sources[0]["actions"].as_array().unwrap().len();
        let key_len = sources[1]["actions"].as_array().unwrap().len();
        assert_eq!(pointer_len, key_len);
        assert_eq!(sources[1]["actions"][0]["value"], "\u{E009}");
        assert_eq!(sources[1]["actions"][key_len - 1]["value"], "\u{E009}");
        assert_eq!(sources[0]["actions"][2]["type"], "pointerMove");
    }

    #[test]
    fn no_key_source_without_modifiers() {
        assert_eq!(with_modifiers(pointer(1, 1, Button::Right, 2), &[]).len(), 1);
    }
}
