//! Lists of effects, actions and play inputs, drawn from `crate::registry`.
//!
//! Items are edited as JSON values and parsed back into the typed card on every change,
//! so a new registry row needs no new form code. Inputs read their value reactively
//! and rows rebuild only when the list's layout changes (an item added, removed,
//! retyped, or switched between a fixed number and a play input), so typing never
//! rebuilds the field under the caret.
use leptos::prelude::*;
use serde::{de::DeserializeOwned, Serialize};
use serde_json::{Map, Value};

use crate::{
    registry::{self, find_null, type_of, EntryDef, FieldDef, FieldKind},
    schema::{CardDef, CardKind, PlayInputSpec, PlayInputType},
};

/// One list on the selected card, as JSON, and a way to replace it.
#[derive(Clone, Copy)]
pub(super) struct ListBinding {
    pub items: Memo<Vec<Value>>,
    /// Replace the list. Fails, changing nothing, if an item doesn't fit the schema.
    pub write: Callback<Vec<Value>, Result<(), String>>,
}

impl ListBinding {
    /// Bind `get`/`set` on card `idx` of `cards`.
    pub fn new<T>(
        cards: RwSignal<Vec<CardDef>>,
        idx: usize,
        get: fn(&CardDef) -> &Vec<T>,
        set: fn(&mut CardDef, Vec<T>),
    ) -> Self
    where
        T: Serialize + DeserializeOwned + Send + Sync + 'static,
    {
        let items = Memo::new(move |_| {
            cards.with(|list| {
                list.get(idx)
                    .map(|c| {
                        get(c)
                            .iter()
                            .filter_map(|x| serde_json::to_value(x).ok())
                            .collect()
                    })
                    .unwrap_or_default()
            })
        });
        let write = Callback::new(move |values: Vec<Value>| {
            let parsed = values
                .into_iter()
                .enumerate()
                .map(|(n, v)| {
                    serde_json::from_value::<T>(v).map_err(|e| format!("Item {}: {e}", n + 1))
                })
                .collect::<Result<Vec<T>, _>>()?;
            cards.update(|list| {
                if let Some(c) = list.get_mut(idx) {
                    set(c, parsed);
                }
            });
            Ok(())
        });
        Self { items, write }
    }
}

/// Replace each item with its type's default: the layout without the values, for
/// `form_shape`.
pub(super) fn blank_items<T>(entries: &'static [EntryDef], items: &mut [T])
where
    T: Serialize + DeserializeOwned,
{
    for item in items {
        let Ok(v) = serde_json::to_value(&*item) else {
            continue;
        };
        if let Some(blank) = registry::find(entries, type_of(&v))
            .and_then(|e| serde_json::from_value::<T>((e.default)()).ok())
        {
            *item = blank;
        }
    }
}

#[derive(Clone, Copy)]
struct Ctx {
    entries: &'static [EntryDef],
    card_kind: CardKind,
    list: ListBinding,
    error: RwSignal<Option<String>>,
    play_inputs: Memo<Vec<PlayInputSpec>>,
    add_play_input: Callback<PlayInputType, String>,
    default_to: Option<&'static str>,
}

impl Ctx {
    fn commit(self, items: Vec<Value>) {
        self.error.set(self.list.write.run(items).err());
    }

    fn edit(self, i: usize, f: impl FnOnce(&mut Value)) {
        let mut items = self.list.items.get_untracked();
        if let Some(v) = items.get_mut(i) {
            f(v);
            self.commit(items);
        }
    }

    fn set(self, i: usize, key: &'static str, value: Option<Value>) {
        self.edit(i, move |v| set_key(v, key, value));
    }

    /// Tracked read of one field, for reactive attributes.
    fn get(self, i: usize, key: &str) -> Option<Value> {
        self.list
            .items
            .with(|items| items.get(i).and_then(|v| v.get(key)).cloned())
    }

    /// Untracked read, for building a row.
    fn peek(self, i: usize, key: &str) -> Option<Value> {
        self.list
            .items
            .with_untracked(|items| items.get(i).and_then(|v| v.get(key)).cloned())
    }

    /// Point every play-input field of `v` at an input of the right type, making one
    /// if the card has none.
    fn link_inputs(self, entry: &EntryDef, v: &mut Value) {
        for f in entry.fields {
            let FieldKind::InputRef(t) = f.kind else {
                continue;
            };
            let current = v.get(f.key).and_then(Value::as_str);
            let inputs = self.play_inputs.get_untracked();
            if current.is_some_and(|k| inputs.iter().any(|i| i.key == k && i.input_type == t)) {
                continue;
            }
            let key = inputs
                .iter()
                .find(|i| i.input_type == t)
                .map(|i| i.key.clone())
                .unwrap_or_else(|| self.add_play_input.run(t));
            set_key(v, f.key, Some(Value::String(key)));
        }
    }

    fn add(self, type_name: &str) {
        let Some(entry) = registry::find(self.entries, type_name) else {
            return;
        };
        let mut v = (entry.default)();
        self.link_inputs(entry, &mut v);
        let mut items = self.list.items.get_untracked();
        items.push(v);
        self.commit(items);
    }

    /// Change item `i` to another type, keeping the fields both types share.
    fn retype(self, i: usize, type_name: &str) {
        let Some(entry) = registry::find(self.entries, type_name) else {
            return;
        };
        let mut items = self.list.items.get_untracked();
        let Some(old) = items.get(i) else {
            return;
        };
        let old_entry = registry::find(self.entries, type_of(old));
        let mut v = (entry.default)();
        for f in entry.fields {
            let same_kind = old_entry
                .and_then(|e| e.field(f.key))
                .is_some_and(|of| of.kind == f.kind);
            if let (true, Some(old_value)) = (same_kind, old.get(f.key)) {
                set_key(&mut v, f.key, Some(old_value.clone()));
            }
        }
        self.link_inputs(entry, &mut v);
        items[i] = v;
        self.commit(items);
    }

    fn reorder(self, i: usize, to: usize) {
        let mut items = self.list.items.get_untracked();
        if i < items.len() && to < items.len() {
            items.swap(i, to);
            self.commit(items);
        }
    }

    fn remove(self, i: usize) {
        let mut items = self.list.items.get_untracked();
        if i < items.len() {
            items.remove(i);
            self.commit(items);
        }
    }
}

fn set_key(v: &mut Value, key: &str, value: Option<Value>) {
    if let Value::Object(map) = v {
        match value {
            Some(value) => {
                map.insert(key.to_string(), value);
            }
            None => {
                map.remove(key);
            }
        }
    }
}

/// What the row's markup depends on: its type, and which number fields read a play input.
fn layout_key(entries: &'static [EntryDef], v: &Value) -> String {
    let ty = type_of(v);
    let mut key = ty.to_string();
    if let Some(entry) = registry::find(entries, ty) {
        for f in entry.fields {
            if matches!(f.kind, FieldKind::NumberOrInput { .. }) {
                key.push(if v.get(f.key).is_some_and(Value::is_object) {
                    'i'
                } else {
                    'n'
                });
            }
        }
    }
    key
}

fn uses_play_inputs(entries: &'static [EntryDef]) -> bool {
    entries.iter().any(|e| {
        e.fields.iter().any(|f| {
            matches!(
                f.kind,
                FieldKind::NumberOrInput { .. } | FieldKind::InputRef(_)
            )
        })
    })
}

fn input_type_label(t: PlayInputType) -> &'static str {
    registry::find(registry::PLAY_INPUTS, registry::play_input_type_name(t))
        .map(|e| e.label)
        .unwrap_or("play")
}

/// Numbers as typed: `0.10000000149011612` (an `f32` 0.1) shows as `0.1`.
fn format_number(v: &Value) -> String {
    if let Some(n) = v.as_i64() {
        return n.to_string();
    }
    let Some(f) = v.as_f64() else {
        return String::new();
    };
    let s = format!("{f:.6}");
    s.trim_end_matches('0').trim_end_matches('.').to_string()
}

/// A list of registry items: effects, one action hook, or play inputs.
#[component]
pub(super) fn RegistryList(
    title: &'static str,
    help: &'static str,
    add_label: &'static str,
    entries: &'static [EntryDef],
    card_kind: CardKind,
    list: ListBinding,
    play_inputs: Memo<Vec<PlayInputSpec>>,
    /// Make a play input of a type and return its key.
    add_play_input: Callback<PlayInputType, String>,
    /// For actions: who an action without `to` goes to.
    #[prop(optional)]
    default_to: Option<&'static str>,
) -> impl IntoView {
    let ctx = Ctx {
        entries,
        card_kind,
        list,
        error: RwSignal::new(None),
        play_inputs,
        add_play_input,
        default_to,
    };
    let watch_inputs = uses_play_inputs(entries);
    let layout = Memo::new(move |_| {
        let rows: Vec<String> = list
            .items
            .with(|items| items.iter().map(|v| layout_key(entries, v)).collect());
        // Rows list the card's play inputs in their selects.
        let inputs: Vec<(String, PlayInputType)> = if watch_inputs {
            play_inputs.with(|p| p.iter().map(|i| (i.key.clone(), i.input_type)).collect())
        } else {
            Vec::new()
        };
        (rows, inputs)
    });
    let reset_add = RwSignal::new(0u32);

    view! {
        <div class="space-y-3">
            <div class="flex flex-wrap items-end justify-between gap-2">
                <div class="min-w-0">
                    <p class="field-label">{title}</p>
                    <p class="text-xs text-slate-400">{help}</p>
                </div>
                <label>
                    <span class="sr-only">{add_label}</span>
                    <select
                        class="input w-auto py-1.5 text-xs"
                        prop:value=move || {
                            reset_add.track();
                            ""
                        }
                        on:change=move |ev| {
                            ctx.add(&event_target_value(&ev));
                            reset_add.update(|n| *n = n.wrapping_add(1));
                        }
                    >
                        <option value="">{add_label}</option>
                        {entries
                            .iter()
                            .filter(|e| e.fits(card_kind))
                            .map(|e| view! { <option value=e.type_name>{e.label}</option> })
                            .collect_view()}
                    </select>
                </label>
            </div>
            {move || ctx.error.get().map(|e| view! { <p class="alert-error" role="alert">{e}</p> })}
            {move || {
                let (rows, _) = layout.get();
                if rows.is_empty() {
                    return view! { <p class="meta-text">"None."</p> }.into_any();
                }
                let count = rows.len();
                list.items
                    .with_untracked(|items| {
                        items.iter().map(|v| type_of(v).to_string()).collect::<Vec<_>>()
                    })
                    .into_iter()
                    .enumerate()
                    .map(|(i, ty)| item_row(ctx, i, count, ty))
                    .collect_view()
                    .into_any()
            }}
        </div>
    }
}

fn item_row(ctx: Ctx, i: usize, count: usize, type_name: String) -> impl IntoView {
    let entry = registry::find(ctx.entries, &type_name);
    let options = ctx
        .entries
        .iter()
        .filter(|e| e.fits(ctx.card_kind) || e.type_name == type_name)
        .map(|e| view! { <option value=e.type_name>{e.label}</option> })
        .collect_view();
    let unknown_option = entry
        .is_none()
        .then(|| view! { <option value=type_name.clone()>{type_name.clone()}</option> });
    let unknown = entry.is_none().then(|| {
        view! {
            <p class="alert-warning text-xs">
                {format!(
                    "Card Studio doesn't know the type \"{type_name}\". Edit it in the raw JSON or remove it."
                )}
            </p>
        }
    });
    let summary = entry.map(|e| e.summary).unwrap_or_default();
    let fits = entry.is_none_or(|e| e.fits(ctx.card_kind));
    let fields = entry
        .filter(|e| !e.fields.is_empty())
        .map(|e| e.fields.iter().map(|f| field_view(ctx, i, f)).collect_view())
        .map(|v| view! { <div class="grid grid-cols-1 gap-3 sm:grid-cols-2">{v}</div> });

    view! {
        <div class="card-subtle space-y-3">
            <div class="flex flex-wrap items-end justify-between gap-2">
                <label class="field-label min-w-0 grow">
                    {format!("#{}", i + 1)}
                    <select form="studio-save" class="input" prop:value=type_name.clone()
                        on:change=move |ev| ctx.retype(i, &event_target_value(&ev))>
                        {options}
                        {unknown_option}
                    </select>
                </label>
                <div class="flex items-center gap-1">
                    <button type="button" class="btn-ghost px-2 py-1 text-xs" disabled={i == 0}
                        aria-label="Move up" on:click=move |_| ctx.reorder(i, i.saturating_sub(1))>"↑"</button>
                    <button type="button" class="btn-ghost px-2 py-1 text-xs" disabled={i + 1 >= count}
                        aria-label="Move down" on:click=move |_| ctx.reorder(i, i + 1)>"↓"</button>
                    <button type="button" class="btn-danger-ghost py-1 text-xs"
                        on:click=move |_| ctx.remove(i)>"Remove"</button>
                </div>
            </div>
            <p class="text-xs text-slate-400">{summary}</p>
            {(!fits).then(|| view! {
                <p class="alert-warning text-xs">
                    {format!(
                        "This doesn't belong on a {}; the pack check will flag it.",
                        kind_name(ctx.card_kind)
                    )}
                </p>
            })}
            {unknown}
            {fields}
        </div>
    }
}

fn kind_name(kind: CardKind) -> &'static str {
    match kind {
        CardKind::Challenge => "challenge",
        CardKind::Curse => "curse",
        CardKind::Powerup => "power-up",
    }
}

fn hint(text: &'static str) -> Option<impl IntoView> {
    (!text.is_empty()).then(|| view! { <span class="field-hint">{text}</span> })
}

fn field_view(ctx: Ctx, i: usize, f: &'static FieldDef) -> AnyView {
    match f.kind {
        FieldKind::Secs => number_field(ctx, i, f, Some(0.0), Some(u32::MAX as f64), false),
        FieldKind::Int { min, max } => {
            let bound = |b: i64| (b != i64::MIN && b != i64::MAX).then_some(b as f64);
            number_field(ctx, i, f, bound(min), bound(max), false)
        }
        FieldKind::Float { min } => number_field(ctx, i, f, Some(min), None, true),
        FieldKind::Bool => view! {
            <label class="inline-flex items-start gap-2 text-sm text-slate-300 cursor-pointer sm:pt-6">
                <input form="studio-save" type="checkbox" class="mt-1"
                    prop:checked=move || ctx.get(i, f.key).and_then(|v| v.as_bool()).unwrap_or(false)
                    on:change=move |ev| ctx.set(i, f.key, Some(Value::Bool(event_target_checked(&ev))))
                />
                <span>{f.label}{hint(f.help)}</span>
            </label>
        }
        .into_any(),
        FieldKind::Text { placeholder } => view! {
            <label class="field-label">
                {f.label}
                <input form="studio-save" type="text" class="input" placeholder=placeholder
                    required=!f.optional
                    prop:value=move || text_of(ctx.get(i, f.key))
                    on:input=move |ev| ctx.set(i, f.key, text_value(f, event_target_value(&ev)))
                />
                {hint(f.help)}
            </label>
        }
        .into_any(),
        FieldKind::LongText => view! {
            <label class="field-label sm:col-span-2">
                {f.label}
                <textarea form="studio-save" class="textarea min-h-16" required=!f.optional
                    prop:value=move || text_of(ctx.get(i, f.key))
                    on:input=move |ev| ctx.set(i, f.key, text_value(f, event_target_value(&ev)))
                ></textarea>
                {hint(f.help)}
            </label>
        }
        .into_any(),
        FieldKind::NumberOrInput { input, min, max } => {
            number_or_input(ctx, i, f, input, min, max)
        }
        FieldKind::InputRef(t) => {
            let current = ctx
                .peek(i, f.key)
                .and_then(|v| v.as_str().map(str::to_string));
            let selected = current.clone().unwrap_or_default();
            view! {
                <label class="field-label">
                    {f.label}
                    <select form="studio-save" class="input" required
                        prop:value=selected
                        on:change=move |ev| {
                            let key = match event_target_value(&ev).as_str() {
                                "__new" => ctx.add_play_input.run(t),
                                key => key.to_string(),
                            };
                            ctx.set(i, f.key, Some(Value::String(key)));
                        }
                    >
                        {input_options(ctx, t, current)}
                    </select>
                    {hint(f.help)}
                </label>
            }
            .into_any()
        }
        FieldKind::Recipient => {
            let default_label = format!(
                "Default: {}",
                ctx.default_to.unwrap_or("the card's usual team")
            );
            view! {
                <label class="field-label">
                    {f.label}
                    <select form="studio-save" class="input"
                        prop:value=move || text_of(ctx.get(i, f.key))
                        on:change=move |ev| {
                            let v = event_target_value(&ev);
                            ctx.set(i, f.key, (!v.is_empty()).then_some(Value::String(v)));
                        }
                    >
                        <option value="">{default_label}</option>
                        <option value="self">"Your team"</option>
                        <option value="target">"The target team"</option>
                        <option value="hunted">"Whoever holds The Box"</option>
                        <option value="all_hunters">"Every Hunter team"</option>
                    </select>
                    {hint(f.help)}
                </label>
            }
            .into_any()
        }
        FieldKind::Deck => view! {
            <label class="field-label">
                {f.label}
                <select form="studio-save" class="input"
                    prop:value=move || text_of(ctx.get(i, f.key))
                    on:change=move |ev| ctx.set(i, f.key, Some(Value::String(event_target_value(&ev))))
                >
                    <option value="challenge">"Challenges"</option>
                    <option value="curse">"Curses"</option>
                </select>
                {hint(f.help)}
            </label>
        }
        .into_any(),
        FieldKind::Params => params_field(ctx, i, f),
    }
}

fn text_of(v: Option<Value>) -> String {
    v.and_then(|v| v.as_str().map(str::to_string))
        .unwrap_or_default()
}

fn text_value(f: &FieldDef, raw: String) -> Option<Value> {
    (!(f.optional && raw.trim().is_empty())).then_some(Value::String(raw))
}

fn number_field(
    ctx: Ctx,
    i: usize,
    f: &'static FieldDef,
    min: Option<f64>,
    max: Option<f64>,
    decimal: bool,
) -> AnyView {
    view! {
        <label class="field-label">
            {f.label}
            {number_input(ctx, i, f.key, f.optional, min, max, decimal)}
            {hint(f.help)}
        </label>
    }
    .into_any()
}

/// A number input that keeps what the user typed (`0.0`, `1.50`) while it still means
/// the stored number, and shows the stored number after outside changes.
fn number_input(
    ctx: Ctx,
    i: usize,
    key: &'static str,
    optional: bool,
    min: Option<f64>,
    max: Option<f64>,
    decimal: bool,
) -> impl IntoView {
    let typed = RwSignal::new(None::<String>);
    view! {
        <input form="studio-save" type="number" class="input font-mono"
            inputmode=if decimal { "decimal" } else { "numeric" }
            step=if decimal { "any" } else { "1" }
            min=min.map(|m| m.to_string())
            max=max.map(|m| m.to_string())
            required=!optional
            prop:value=move || {
                let stored = ctx.get(i, key).filter(Value::is_number);
                let stored_num = stored.as_ref().and_then(Value::as_f64);
                match typed.get_untracked() {
                    Some(t) if t.trim().parse::<f64>().ok() == stored_num => t,
                    _ => stored.as_ref().map(format_number).unwrap_or_default(),
                }
            }
            on:input=move |ev| {
                let raw = event_target_value(&ev);
                typed.set(Some(raw.clone()));
                let raw = raw.trim();
                if raw.is_empty() {
                    if optional {
                        ctx.set(i, key, None);
                    }
                    return;
                }
                let value = if decimal {
                    raw.parse::<f64>()
                        .ok()
                        .and_then(serde_json::Number::from_f64)
                        .map(Value::Number)
                } else {
                    raw.parse::<i64>().ok().map(Value::from)
                };
                if let Some(v) = value {
                    ctx.set(i, key, Some(v));
                }
            }
        />
    }
}

fn input_options(ctx: Ctx, t: PlayInputType, current: Option<String>) -> impl IntoView {
    let inputs: Vec<PlayInputSpec> = ctx
        .play_inputs
        .get_untracked()
        .into_iter()
        .filter(|p| p.input_type == t)
        .collect();
    let missing = current
        .filter(|k| !k.is_empty() && !inputs.iter().any(|p| p.key == *k))
        .map(|k| view! { <option value=k.clone()>{format!("{k} (missing input)")}</option> });
    view! {
        {missing}
        {inputs
            .into_iter()
            .map(|p| {
                let text = if p.label.is_empty() {
                    format!("Player picks: {}", p.key)
                } else {
                    format!("Player picks: {} ({})", p.label, p.key)
                };
                view! { <option value=p.key>{text}</option> }
            })
            .collect_view()}
        <option value="__new">
            {format!("+ New {} input", input_type_label(t).to_lowercase())}
        </option>
    }
}

fn number_or_input(
    ctx: Ctx,
    i: usize,
    f: &'static FieldDef,
    t: PlayInputType,
    min: f64,
    max: f64,
) -> AnyView {
    let input_key = ctx
        .peek(i, f.key)
        .as_ref()
        .and_then(|v| v.get("input"))
        .and_then(Value::as_str)
        .map(str::to_string);
    let fixed = input_key.is_none();
    let mode = input_key.clone().unwrap_or_else(|| "__fixed".to_string());
    let fallback = ctx
        .list
        .items
        .with_untracked(|items| items.get(i).map(|v| type_of(v).to_string()))
        .and_then(|ty| registry::find(ctx.entries, &ty))
        .and_then(|e| (e.default)().get(f.key).filter(|v| v.is_number()).cloned())
        .unwrap_or_else(|| Value::from(min));
    view! {
        <div class="field-label space-y-1">
            <span>{f.label}</span>
            <select form="studio-save" class="input" aria-label=format!("{} source", f.label)
                prop:value=mode
                on:change=move |ev| {
                    let value = match event_target_value(&ev).as_str() {
                        "__fixed" => fallback.clone(),
                        "__new" => input_ref(ctx.add_play_input.run(t)),
                        key => input_ref(key.to_string()),
                    };
                    ctx.set(i, f.key, Some(value));
                }
            >
                <option value="__fixed">"A fixed value"</option>
                {input_options(ctx, t, input_key)}
            </select>
            {fixed.then(|| number_input(ctx, i, f.key, false, Some(min), Some(max), true))}
            {hint(f.help)}
        </div>
    }
    .into_any()
}

fn input_ref(key: String) -> Value {
    let mut map = Map::new();
    map.insert("input".to_string(), Value::String(key));
    Value::Object(map)
}

/// Handler parameters as a JSON object. Text that isn't a valid object stays in the box
/// with a message; the card keeps the last valid parameters.
fn params_field(ctx: Ctx, i: usize, f: &'static FieldDef) -> AnyView {
    let draft = RwSignal::new(None::<String>);
    let problem = RwSignal::new(None::<String>);
    view! {
        <label class="field-label sm:col-span-2">
            {f.label}
            <textarea form="studio-save" class="textarea min-h-20 font-mono" placeholder="{ }"
                prop:value=move || {
                    let stored = ctx.get(i, f.key);
                    draft.get_untracked().unwrap_or_else(|| {
                        stored
                            .filter(|v| v.as_object().is_some_and(|m| !m.is_empty()))
                            .and_then(|v| serde_json::to_string_pretty(&v).ok())
                            .unwrap_or_default()
                    })
                }
                on:input=move |ev| {
                    let raw = event_target_value(&ev);
                    draft.set(Some(raw.clone()));
                    if raw.trim().is_empty() {
                        problem.set(None);
                        ctx.set(i, f.key, None);
                        return;
                    }
                    match serde_json::from_str::<Value>(&raw) {
                        Ok(v @ Value::Object(_)) => match find_null(&v, f.key) {
                            Some(path) => problem.set(Some(format!(
                                "{path} is null; TOML has no null. Remove it or give it a value."
                            ))),
                            None => {
                                problem.set(None);
                                ctx.set(i, f.key, Some(v));
                            }
                        },
                        Ok(_) => problem.set(Some(
                            "Parameters must be a JSON object: { \"name\": value }".to_string(),
                        )),
                        Err(e) => problem.set(Some(format!("Not valid JSON yet: {e}"))),
                    }
                }
            ></textarea>
            {move || problem.get().map(|p| view! { <span class="field-hint text-amber-300">{p}</span> })}
            {hint(f.help)}
        </label>
    }
    .into_any()
}
