//! Thin bindings to the vendored MapLibre GL and Terra Draw (`public/vendor`,
//! fetched by `scripts/vendor-map.sh`). They load with a dynamic `import()`
//! the first time a map opens, so pages without a map never fetch them.
//!
//! A map belongs to an [`Owned`] from the moment it's made, so dropping a
//! [`SectorView`], a [`SectorDraw`] or an opening that never finished removes
//! it: phones, iPhones above all, only allow a few WebGL contexts and don't
//! free them for detached canvases.
use std::cell::RefCell;

use js_sys::{Array, Function, Promise, Reflect, JSON};
use serde_json::{json, Value};
use wasm_bindgen::{closure::Closure, prelude::*, JsCast};
use wasm_bindgen_futures::JsFuture;

use card_studio::{card_drawing::Tone, card_table::Heat};
use flow::gps::{self, LonLat, Position};

use super::Spot;
use crate::models::{IndicatorKind, IndicatorShape, MapIndicator, Sector};

const MAPLIBRE: &str = "/vendor/maplibre-gl-6.23.0/maplibre-gl.mjs";
const MAPLIBRE_CSS: &str = "/vendor/maplibre-gl-6.23.0/maplibre-gl.css";
const TERRA_DRAW: &str = "/vendor/terra-draw-1.41.0/terra-draw.modern.js";
/// Named for Terra Draw's version too: it imports that copy by path.
const ADAPTER: &str =
    "/vendor/terra-draw-maplibre-gl-adapter-1.5.0-terra-draw-1.41.0/terra-draw-maplibre-gl-adapter.modern.js";
/// A font both of OpenFreeMap's styles use, so its glyphs are there.
const FONT: &str = "Noto Sans Regular";

const SECTOR: &str = "#22d3ee";
const SELECTED: &str = "#f472b6";

/// A base map and the colours that stand out on it.
struct Palette {
    /// OpenFreeMap's style: free vector tiles that need no key.
    style: &'static str,
    sector: &'static str,
    answer: &'static str,
    spot: &'static str,
    /// Names, and the halo that lifts them and the spots off the map.
    ink: &'static str,
    paper: &'static str,
}

const DARK: Palette = Palette {
    style: "https://tiles.openfreemap.org/styles/dark",
    sector: SECTOR,
    answer: "#fbbf24",
    spot: "#f472b6",
    ink: "#e2e8f0",
    paper: "#020617",
};

const LIGHT: Palette = Palette {
    style: "https://tiles.openfreemap.org/styles/positron",
    sector: "#0e7490",
    answer: "#c2410c",
    spot: "#be185d",
    ink: "#0f172a",
    paper: "#ffffff",
};

impl Palette {
    fn of(tone: Tone) -> &'static Self {
        match tone {
            Tone::Light => &LIGHT,
            Tone::Dark => &DARK,
        }
    }
}

#[wasm_bindgen]
extern "C" {
    type Map;
    #[wasm_bindgen(method, catch, js_name = addSource)]
    fn add_source(this: &Map, id: &str, source: &JsValue) -> Result<(), JsValue>;
    #[wasm_bindgen(method, js_name = getSource)]
    fn get_source(this: &Map, id: &str) -> JsValue;
    #[wasm_bindgen(method, catch, js_name = addLayer)]
    fn add_layer(this: &Map, layer: &JsValue) -> Result<(), JsValue>;
    #[wasm_bindgen(method, catch, js_name = setLayoutProperty)]
    fn set_layout_property(this: &Map, layer: &str, name: &str, value: &JsValue) -> Result<(), JsValue>;
    #[wasm_bindgen(method, js_name = addControl)]
    fn add_control(this: &Map, control: &JsValue, position: &str);
    #[wasm_bindgen(method, js_name = cameraForBounds)]
    fn camera_for_bounds(this: &Map, bounds: &JsValue, options: &JsValue) -> JsValue;
    #[wasm_bindgen(method, js_name = jumpTo)]
    fn jump_to(this: &Map, options: &JsValue);
    #[wasm_bindgen(method, js_name = getBounds)]
    fn bounds(this: &Map) -> LngLatBounds;
    #[wasm_bindgen(method, js_name = getCenter)]
    fn get_center(this: &Map) -> JsValue;
    #[wasm_bindgen(method, js_name = getContainer)]
    fn container(this: &Map) -> web_sys::HtmlElement;
    #[wasm_bindgen(method)]
    fn once(this: &Map, event: &str, listener: &Function);
    #[wasm_bindgen(method, js_name = on)]
    fn on_map(this: &Map, event: &str, listener: &Function);
    #[wasm_bindgen(method, js_name = off)]
    fn off_map(this: &Map, event: &str, listener: &Function);
    #[wasm_bindgen(method, catch)]
    fn remove(this: &Map) -> Result<(), JsValue>;

    type LngLatBounds;
    #[wasm_bindgen(method)]
    fn contains(this: &LngLatBounds, at: &JsValue) -> bool;

    type GeoJsonSource;
    #[wasm_bindgen(method, js_name = setData)]
    fn set_data(this: &GeoJsonSource, data: &JsValue);

    type TerraDraw;
    #[wasm_bindgen(method)]
    fn start(this: &TerraDraw);
    #[wasm_bindgen(method, catch)]
    fn stop(this: &TerraDraw) -> Result<(), JsValue>;
    #[wasm_bindgen(method, catch, js_name = setMode)]
    fn set_mode(this: &TerraDraw, mode: &str) -> Result<(), JsValue>;
    #[wasm_bindgen(method, catch, js_name = addFeatures)]
    fn add_features(this: &TerraDraw, features: &JsValue) -> Result<JsValue, JsValue>;
    #[wasm_bindgen(method, catch, js_name = removeFeatures)]
    fn remove_features(this: &TerraDraw, ids: &JsValue) -> Result<(), JsValue>;
    #[wasm_bindgen(method, js_name = getSnapshotFeature)]
    fn snapshot_feature(this: &TerraDraw, id: &str) -> JsValue;
    #[wasm_bindgen(method, js_name = getSnapshot)]
    fn snapshot(this: &TerraDraw) -> Array;
    #[wasm_bindgen(method, catch, js_name = updateFeatureGeometry)]
    fn update_feature_geometry(this: &TerraDraw, id: &str, geometry: &JsValue) -> Result<(), JsValue>;
    #[wasm_bindgen(method, catch, js_name = selectFeature)]
    fn select_feature(this: &TerraDraw, id: &str) -> Result<(), JsValue>;
    #[wasm_bindgen(method, catch, js_name = deselectFeature)]
    fn deselect_feature(this: &TerraDraw, id: &str) -> Result<(), JsValue>;
    #[wasm_bindgen(method)]
    fn on(this: &TerraDraw, event: &str, listener: &Function);
    #[wasm_bindgen(method)]
    fn off(this: &TerraDraw, event: &str, listener: &Function);
}

/// A listener for a named event, kept to take it off again.
type Listener<F> = (&'static str, Closure<F>);

/// A map this side owns. Dropping it takes its listeners off and removes it,
/// which frees its WebGL context.
struct Owned {
    map: Map,
    listeners: Vec<Listener<dyn FnMut(JsValue)>>,
}

impl Owned {
    fn listen(&mut self, event: &'static str, listener: Closure<dyn FnMut(JsValue)>) {
        self.map.on_map(event, listener.as_ref().unchecked_ref());
        self.listeners.push((event, listener));
    }

    fn unlisten(&mut self, event: &str) {
        self.listeners.retain(|(e, listener)| {
            let keep = *e != event;
            if !keep {
                self.map.off_map(e, listener.as_ref().unchecked_ref());
            }
            keep
        });
    }
}

impl std::ops::Deref for Owned {
    type Target = Map;

    fn deref(&self) -> &Map {
        &self.map
    }
}

impl Drop for Owned {
    fn drop(&mut self) {
        for (event, listener) in &self.listeners {
            self.map.off_map(event, listener.as_ref().unchecked_ref());
        }
        let _ = self.map.remove();
    }
}

/// `import()` each module, together. The page has no bundler, and a function
/// made here never changes, unlike a wasm-bindgen snippet file that a
/// long-cached page might miss.
async fn import(urls: &[&str]) -> Result<Vec<JsValue>, JsValue> {
    let import = Function::new_with_args("url", "return import(url)");
    let pending = Array::new();
    for url in urls {
        pending.push(&import.call1(&JsValue::NULL, &(*url).into())?);
    }
    let modules = JsFuture::from(Promise::all(&pending)).await?;
    Ok(modules.unchecked_into::<Array>().iter().collect())
}

/// Add MapLibre's stylesheet to the page, once.
fn add_stylesheet() -> Result<(), JsValue> {
    let document = web_sys::window().and_then(|w| w.document()).ok_or("no document")?;
    if document.query_selector("link[data-maplibre]")?.is_some() {
        return Ok(());
    }
    let link = document.create_element("link")?;
    link.set_attribute("rel", "stylesheet")?;
    link.set_attribute("href", MAPLIBRE_CSS)?;
    link.set_attribute("data-maplibre", "")?;
    document.query_selector("head")?.ok_or("no head")?.append_child(&link)?;
    Ok(())
}

fn js(value: Value) -> JsValue {
    JSON::parse(&value.to_string()).unwrap_or(JsValue::UNDEFINED)
}

fn rust(value: &JsValue) -> Option<Value> {
    let text: String = JSON::stringify(value).ok()?.into();
    serde_json::from_str(&text).ok()
}

fn get(object: &JsValue, key: &str) -> Result<JsValue, JsValue> {
    Reflect::get(object, &key.into())
}

/// `new module[class](options)`.
fn construct(module: &JsValue, class: &str, options: &JsValue) -> Result<JsValue, JsValue> {
    let class: Function = get(module, class)?.dyn_into()?;
    Reflect::construct(&class, &Array::of1(options))
}

fn describe(error: JsValue) -> String {
    let message = error
        .dyn_ref::<js_sys::Error>()
        .map(|e| String::from(e.message()))
        .or_else(|| error.as_string())
        .unwrap_or_default();
    if message.contains("WebGL") {
        "this browser can't draw maps (it needs WebGL2)".to_string()
    } else if message.is_empty() {
        "something went wrong".to_string()
    } else {
        message
    }
}

/// A closed GeoJSON ring from an open outline.
fn ring(outline: &[LonLat]) -> Vec<LonLat> {
    let mut ring = outline.to_vec();
    if let Some(&first) = outline.first() {
        ring.push(first);
    }
    ring
}

fn polygon(outline: &[LonLat]) -> Value {
    json!({ "type": "Polygon", "coordinates": [ring(outline)] })
}

/// Sectors as GeoJSON, `answer` marking the ones Echo named.
fn collection<'a>(sectors: impl IntoIterator<Item = (&'a Sector, bool)>) -> JsValue {
    let features: Vec<Value> = sectors
        .into_iter()
        .map(|(s, answer)| {
            json!({
                "type": "Feature",
                "geometry": polygon(&s.outline),
                "properties": { "name": s.name, "answer": answer },
            })
        })
        .collect();
    js(json!({ "type": "FeatureCollection", "features": features }))
}

/// Move a map to frame `outlines`, or the world if there are none. Returns
/// `true` when `outlines` were framed into a valid camera.
fn place<'a>(map: &Map, outlines: impl IntoIterator<Item = &'a [LonLat]>, padding: Value) -> bool {
    match gps::outline_bounds(outlines) {
        Some(bounds) => {
            let options = js(json!({ "padding": padding, "maxZoom": 15 }));
            let camera = map.camera_for_bounds(&js(json!(bounds)), &options);
            if !camera.is_null() && !camera.is_undefined() {
                // `jumpTo` fires `movestart` without a zooming flag, so an active
                // GeolocateControl drops to background instead of yanking the map
                // back on the next GPS fix.
                map.jump_to(&camera);
                return true;
            }
            false
        }
        None => {
            map.jump_to(&js(json!({ "center": [0, 20], "zoom": 1 })));
            false
        }
    }
}

/// Clamp `top`/`bottom`/`left`/`right` padding to at most half the canvas
/// dimensions so `cameraForBounds` still succeeds on short landscape screens.
fn scaled_padding(map: &Map, top: i32, bottom: i32, left: i32, right: i32) -> Value {
    let el = map.container();
    let max_v = (el.client_height().max(0) / 2).max(0);
    let max_h = (el.client_width().max(0) / 2).max(0);
    let scale_pair = |a: i32, b: i32, max_sum: i32| {
        let sum = a + b;
        if sum > max_sum && sum > 0 {
            let k = max_sum as f64 / sum as f64;
            ((a as f64 * k).floor() as i32, (b as f64 * k).floor() as i32)
        } else {
            (a, b)
        }
    };
    let (top, bottom) = scale_pair(top, bottom, max_v);
    let (left, right) = scale_pair(left, right, max_h);
    json!({ "top": top, "bottom": bottom, "left": left, "right": right })
}

/// Padding for the full-screen player / Gamemaster live map, clear of the GPS
/// pill, zoom buttons and scale bar when vertical space allows.
fn live_padding(map: &Map) -> Value {
    scaled_padding(map, 64, 44, 32, 64)
}

/// Padding that clears the zoom buttons on the right.
fn standard_padding(map: &Map) -> Value {
    scaled_padding(map, 32, 32, 32, 56)
}

/// A map in `container`, once its style has loaded. If the style can't load,
/// or the future is dropped first, the map is removed.
async fn open_map(
    maplibre: &JsValue,
    container: &web_sys::HtmlElement,
    palette: &Palette,
    cooperative: bool,
) -> Result<Owned, JsValue> {
    add_stylesheet()?;
    let options = js(json!({
        "style": palette.style,
        "center": [0, 20],
        "zoom": 1,
        "attributionControl": { "compact": true },
        "dragRotate": false,
        "pitchWithRotate": false,
        "touchPitch": false,
        "maxPitch": 0,
        // Inside a scrolling drawer, one finger scrolls the page and two move the map.
        "cooperativeGestures": cooperative,
    }));
    Reflect::set(&options, &"container".into(), container)?;
    let mut map = Owned {
        map: construct(maplibre, "Map", &options)?.unchecked_into(),
        listeners: Vec::new(),
    };
    if let Ok(touch) = get(&map, "touchZoomRotate") {
        if let Ok(disable) = get(&touch, "disableRotation").and_then(|f| f.dyn_into::<Function>()) {
            disable.call0(&touch)?;
        }
    }
    let navigation = construct(maplibre, "NavigationControl", &js(json!({ "showCompass": false })))?;
    map.add_control(&navigation, "top-right");
    // A style that can't load never fires `load`, only `error`. A tile's
    // error names its source, and doesn't stop the map loading.
    let reject = std::rc::Rc::new(RefCell::new(None::<Function>));
    let loaded = Promise::new(&mut |resolve, fail| {
        map.once("load", &resolve);
        *reject.borrow_mut() = Some(fail);
    });
    map.listen(
        "error",
        Closure::new(move |event: JsValue| {
            if get(&event, "sourceId").is_ok_and(|id| id.is_undefined()) {
                if let Some(reject) = reject.borrow_mut().take() {
                    let error = get(&event, "error").unwrap_or(event);
                    let _ = reject.call1(&JsValue::NULL, &error);
                }
            }
        }),
    );
    JsFuture::from(loaded).await?;
    map.unlisten("error");
    Ok(map)
}

/// Add an empty source of shapes, to fill with `set_data`.
fn add_shapes(map: &Map, id: &str) -> Result<(), JsValue> {
    map.add_source(id, &js(json!({ "type": "geojson", "data": { "type": "FeatureCollection", "features": [] } })))
}

/// Sector names, drawn over their outlines.
fn add_names(map: &Map, palette: &Palette) -> Result<(), JsValue> {
    map.add_layer(&js(json!({
        "id": "sector-names",
        "type": "symbol",
        "source": "sectors",
        "layout": {
            "text-field": ["get", "name"],
            "text-font": [FONT],
            "text-size": 13,
            "text-max-width": 8,
        },
        "paint": {
            "text-color": palette.ink,
            "text-halo-color": palette.paper,
            "text-halo-width": 1.5,
        },
    })))
}

fn sectors_source(map: &Map) -> GeoJsonSource {
    map.get_source("sectors").unchecked_into()
}

fn geojson_source(map: &Map, id: &str) -> GeoJsonSource {
    map.get_source(id).unchecked_into()
}

fn indicator_colour(kind: IndicatorKind) -> &'static str {
    match kind {
        IndicatorKind::Box => "#a855f7",
        IndicatorKind::Spoof => "#f472b6",
        IndicatorKind::TeamPin => "#34d399",
        IndicatorKind::Echo => "#fbbf24",
        IndicatorKind::RadiusIn => "#22c55e",
        IndicatorKind::RadiusOut => "#f43f5e",
        IndicatorKind::RadiusUnsure => "#fbbf24",
        IndicatorKind::Bearing => "#38bdf8",
        IndicatorKind::TargetSpot => "#f97316",
        IndicatorKind::Heat(heat) => match heat {
            Heat::ReallyCold => "#60a5fa",
            Heat::Cold => "#38bdf8",
            Heat::Lukewarm => "#2dd4bf",
            Heat::Warm => "#facc15",
            Heat::Hot => "#fb923c",
            Heat::ReallyHot => "#f97316",
            Heat::Burning => "#ef4444",
            Heat::OnFire => "#dc2626",
        },
    }
}

fn indicator_radius(kind: IndicatorKind) -> f64 {
    match kind {
        IndicatorKind::Box => 9.0,
        IndicatorKind::Spoof | IndicatorKind::TeamPin => 8.0,
        IndicatorKind::Bearing => 6.0,
        IndicatorKind::Heat(_) => 7.0,
        _ => 5.0,
    }
}

fn point_feature(at: Position, color: &str, radius: f64, label: &str) -> Value {
    json!({
        "type": "Feature",
        "geometry": { "type": "Point", "coordinates": [at.lon, at.lat] },
        "properties": { "color": color, "radius": radius, "label": label },
    })
}

fn indicator_bounds_outline(indicator: &MapIndicator) -> Vec<LonLat> {
    match &indicator.shape {
        IndicatorShape::Point { at, accuracy_m } => gps::circle_outline(*at, accuracy_m.max(120.0)),
        IndicatorShape::Path { points, marker } => {
            let mut out = points.clone();
            out.push([marker.lon, marker.lat]);
            out
        }
        IndicatorShape::Area { outline, centre } => {
            let mut out = outline.clone();
            if let Some(c) = centre {
                out.push([c.lon, c.lat]);
            }
            out
        }
    }
}

fn indicator_collections(sectors: &[Sector], indicators: &[MapIndicator], server_now: i64) -> (JsValue, JsValue, JsValue) {
    let mut areas = Vec::new();
    let mut lines = Vec::new();
    let mut points = Vec::new();
    for ind in indicators {
        let stale_box = ind.kind == IndicatorKind::Box
            && ind.at_unix.is_some_and(|at| server_now - at >= 120);
        let color = if stale_box { "#f59e0b" } else { indicator_colour(ind.kind) };
        let label_text: std::borrow::Cow<'_, str> = if stale_box {
            std::borrow::Cow::Owned(format!("{} (stale)", ind.label))
        } else {
            std::borrow::Cow::Borrowed(&ind.label)
        };
        match &ind.shape {
            IndicatorShape::Point { at, accuracy_m } => {
                if *accuracy_m >= 5.0 {
                    let ring_outline = gps::circle_outline(*at, *accuracy_m);
                    areas.push(json!({
                        "type": "Feature",
                        "geometry": polygon(&ring_outline),
                        "properties": { "color": color, "opacity": 0.12, "width": 1.25, "dashed": true },
                    }));
                }
                points.push(point_feature(*at, color, indicator_radius(ind.kind), &label_text));
            }
            IndicatorShape::Path { points: coords, marker } => {
                if coords.len() >= 2 {
                    lines.push(json!({
                        "type": "Feature",
                        "geometry": { "type": "LineString", "coordinates": coords },
                        "properties": { "color": color },
                    }));
                }
                points.push(point_feature(*marker, color, indicator_radius(ind.kind), &label_text));
            }
            IndicatorShape::Area { outline, centre } => {
                let dashed = matches!(ind.kind, IndicatorKind::RadiusOut | IndicatorKind::RadiusUnsure);
                let opacity = match ind.kind {
                    IndicatorKind::Echo => 0.24,
                    IndicatorKind::TargetSpot => 0.18,
                    IndicatorKind::RadiusIn => 0.14,
                    _ => 0.06,
                };
                if outline.len() >= 3 {
                    areas.push(json!({
                        "type": "Feature",
                        "geometry": polygon(outline),
                        "properties": { "color": color, "opacity": opacity, "width": 2.5, "dashed": dashed },
                    }));
                }
                // Avoid drawing a duplicate Echo label directly on top of a matching
                // sector polygon that already renders its own name.
                let matches_sector = ind.kind == IndicatorKind::Echo
                    && sectors.iter().any(|s| s.outline == *outline);
                if let Some(c) = centre {
                    let dot_r = if ind.kind == IndicatorKind::TargetSpot { 7.5 } else { 5.5 };
                    points.push(point_feature(*c, color, dot_r, &label_text));
                } else if !matches_sector {
                    if let Some([lo, hi]) = gps::outline_bounds([outline.as_slice()]) {
                        let mid = Position {
                            lat: (lo[1] + hi[1]) / 2.0,
                            lon: (lo[0] + hi[0]) / 2.0,
                            accuracy_m: 0.0,
                        };
                        points.push(point_feature(mid, color, 0.0, &label_text));
                    }
                }
            }
        }
    }
    (
        js(json!({ "type": "FeatureCollection", "features": areas })),
        js(json!({ "type": "FeatureCollection", "features": lines })),
        js(json!({ "type": "FeatureCollection", "features": points })),
    )
}

/// Points on a [`SectorView`], each a dot with its name.
fn spot_collection(spots: &[Spot]) -> JsValue {
    let features: Vec<Value> = spots
        .iter()
        .map(|Spot { at, name }| {
            json!({ "type": "Feature", "geometry": { "type": "Point", "coordinates": [at.lon, at.lat] }, "properties": { "name": name } })
        })
        .collect();
    js(json!({ "type": "FeatureCollection", "features": features }))
}

/// A map that shows the game's sectors, Echo's answer picked out, and where
/// shared proof was sent from.
pub struct SectorView {
    map: Owned,
    /// What `show` last framed.
    framed: RefCell<Vec<Vec<LonLat>>>,
}

pub enum ViewMode {
    /// Leave one finger to scroll the containing page.
    Inline,
    Card,
    /// Full-screen player map with local GPS tracking and live indicators.
    Player,
    /// Full-screen location picker for choosing a map spot.
    Picker,
    /// Gamemaster live tactical map with scale and optional GPS tracking.
    Admin,
}

impl SectorView {
    pub async fn open(container: &web_sys::HtmlElement, tone: Tone, mode: ViewMode) -> Result<Self, String> {
        let palette = Palette::of(tone);
        let modules = import(&[MAPLIBRE]).await.map_err(describe)?;
        let map = open_map(&modules[0], container, palette, matches!(mode, ViewMode::Inline))
            .await.map_err(describe)?;
        if matches!(mode, ViewMode::Player | ViewMode::Picker | ViewMode::Admin) {
            // The control starts watching only on a tap. MapLibre removes
            // its watch with the map. The game never receives this fix.
            let locate = construct(&modules[0], "GeolocateControl", &js(json!({
                "positionOptions": { "enableHighAccuracy": true, "timeout": 15000, "maximumAge": 0 },
                "trackUserLocation": true,
                "showAccuracyCircle": true,
                "fitBoundsOptions": { "maxZoom": 17 },
            }))).map_err(describe)?;
            map.add_control(&locate, "top-left");
            if matches!(mode, ViewMode::Player) {
                if let Ok(Some(btn)) = container.query_selector(".maplibregl-ctrl-geolocate") {
                    let _ = btn.set_attribute("title", "Your location stays on this phone.");
                }
            }
            let scale = construct(&modules[0], "ScaleControl", &js(json!({ "unit": "metric" }))).map_err(describe)?;
            map.add_control(&scale, "bottom-left");
        }
        // Small enough that the credits would cover the map: fold them behind
        // their ⓘ button until asked for.
        if let Ok(Some(credits)) = container.query_selector(".maplibregl-compact-show") {
            credits.set_class_name(&credits.class_name().replace("maplibregl-compact-show", ""));
        }
        let view = Self { map, framed: RefCell::default() };
        view.layers(palette).map_err(describe)?;
        Ok(view)
    }

    fn layers(&self, palette: &Palette) -> Result<(), JsValue> {
        let map = &self.map;
        add_shapes(map, "sectors")?;
        let colour = json!(["case", ["get", "answer"], palette.answer, palette.sector]);
        map.add_layer(&js(json!({
            "id": "sector-fill",
            "type": "fill",
            "source": "sectors",
            "paint": { "fill-color": colour, "fill-opacity": ["case", ["get", "answer"], 0.3, 0.08] },
        })))?;
        map.add_layer(&js(json!({
            "id": "sector-line",
            "type": "line",
            "source": "sectors",
            "paint": { "line-color": colour, "line-width": ["case", ["get", "answer"], 3, 1.5] },
        })))?;
        add_names(map, palette)?;
        add_shapes(map, "spots")?;
        map.add_layer(&js(json!({
            "id": "spots",
            "type": "circle",
            "source": "spots",
            "paint": {
                "circle-radius": 7,
                "circle-color": palette.spot,
                "circle-stroke-color": palette.paper,
                "circle-stroke-width": 2,
            },
        })))?;
        map.add_layer(&js(json!({
            "id": "spot-names",
            "type": "symbol",
            "source": "spots",
            "layout": {
                "text-field": ["get", "name"],
                "text-font": [FONT],
                "text-size": 14,
                // Whichever side of its dot has room.
                "text-variable-anchor": ["top", "bottom", "left", "right"],
                "text-radial-offset": 0.8,
                "text-justify": "auto",
            },
            "paint": {
                "text-color": palette.ink,
                "text-halo-color": palette.paper,
                "text-halo-width": 2,
            },
        })))?;
        add_shapes(map, "indicator-areas")?;
        map.add_layer(&js(json!({
            "id": "indicator-area-fill",
            "type": "fill",
            "source": "indicator-areas",
            "paint": {
                "fill-color": ["get", "color"],
                "fill-opacity": ["get", "opacity"],
            },
        })))?;
        map.add_layer(&js(json!({
            "id": "indicator-area-line",
            "type": "line",
            "source": "indicator-areas",
            "filter": ["!", ["get", "dashed"]],
            "paint": {
                "line-color": ["get", "color"],
                "line-width": ["get", "width"],
            },
        })))?;
        map.add_layer(&js(json!({
            "id": "indicator-area-dashed",
            "type": "line",
            "source": "indicator-areas",
            "filter": ["get", "dashed"],
            "paint": {
                "line-color": ["get", "color"],
                "line-width": ["get", "width"],
                "line-dasharray": [4, 3],
            },
        })))?;
        add_shapes(map, "indicator-lines")?;
        map.add_layer(&js(json!({
            "id": "indicator-line",
            "type": "line",
            "source": "indicator-lines",
            "paint": {
                "line-color": ["get", "color"],
                "line-width": 2.5,
                "line-dasharray": [5, 3],
            },
        })))?;
        add_shapes(map, "indicator-points")?;
        map.add_layer(&js(json!({
            "id": "indicator-dot",
            "type": "circle",
            "source": "indicator-points",
            "filter": [">", ["get", "radius"], 0],
            "paint": {
                "circle-radius": ["get", "radius"],
                "circle-color": ["get", "color"],
                "circle-stroke-color": palette.paper,
                "circle-stroke-width": 2.5,
            },
        })))?;
        map.add_layer(&js(json!({
            "id": "indicator-label",
            "type": "symbol",
            "source": "indicator-points",
            "layout": {
                "text-field": ["get", "label"],
                "text-font": [FONT],
                "text-size": 13,
                "text-variable-anchor": ["top", "bottom", "left", "right"],
                "text-radial-offset": 0.9,
                "text-justify": "auto",
            },
            "paint": {
                "text-color": palette.ink,
                "text-halo-color": palette.paper,
                "text-halo-width": 2,
            },
        })))
    }

    /// Update the live map's sectors and role-scoped indicators. On `first`,
    /// frame the sectors (or indicators if no sectors exist yet); subsequent
    /// updates leave the user's camera alone. Returns true only when framing
    /// succeeded.
    pub fn show_live(&self, sectors: &[Sector], indicators: &[MapIndicator], server_now: i64, first: bool) -> bool {
        sectors_source(&self.map).set_data(&collection(sectors.iter().map(|s| (s, false))));
        let (areas, lines, points) = indicator_collections(sectors, indicators, server_now);
        geojson_source(&self.map, "indicator-areas").set_data(&areas);
        geojson_source(&self.map, "indicator-lines").set_data(&lines);
        geojson_source(&self.map, "indicator-points").set_data(&points);
        let _ = self.map.container().set_attribute("data-indicators", &indicators.len().to_string());
        if first {
            if !sectors.is_empty() {
                return self.frame(sectors);
            }
            if !indicators.is_empty() {
                let outlines: Vec<Vec<LonLat>> = indicators.iter().map(indicator_bounds_outline).collect();
                return place(&self.map, outlines.iter().map(Vec::as_slice), live_padding(&self.map));
            }
        }
        false
    }

    /// Update only the sectors layer (leaving any picker pin untouched) and
    /// frame on `first`. Returns true only when framing succeeded.
    pub fn set_sectors(&self, sectors: &[Sector], first: bool) -> bool {
        sectors_source(&self.map).set_data(&collection(sectors.iter().map(|s| (s, false))));
        if first && !sectors.is_empty() {
            return self.frame(sectors);
        }
        false
    }

    pub fn clear_indicators(&self) {
        let empty = js(json!({ "type": "FeatureCollection", "features": [] }));
        geojson_source(&self.map, "indicator-areas").set_data(&empty);
        geojson_source(&self.map, "indicator-lines").set_data(&empty);
        geojson_source(&self.map, "indicator-points").set_data(&empty);
        let _ = self.map.container().set_attribute("data-indicators", "0");
    }

    /// Listen for map taps/clicks and report their `[lat, lon]` coordinates.
    pub fn on_click(&mut self, on_pick: impl Fn(Position) + 'static) {
        self.map.unlisten("click");
        self.map.listen(
            "click",
            Closure::new(move |event: JsValue| {
                let Ok(lng_lat) = get(&event, "lngLat") else { return };
                let Ok(lat) = get(&lng_lat, "lat").and_then(|v| v.as_f64().ok_or(JsValue::NULL)) else {
                    return;
                };
                let Ok(lng) = get(&lng_lat, "lng").and_then(|v| v.as_f64().ok_or(JsValue::NULL)) else {
                    return;
                };
                let pos = Position {
                    lat,
                    lon: lng,
                    accuracy_m: 0.0,
                };
                if pos.is_valid() {
                    on_pick(pos);
                }
            }),
        );
    }

    /// Draw (or clear) the candidate target pin in location-picker mode.
    pub fn show_pick(&self, at: Option<Position>, inside: bool, label: &str) {
        let empty = js(json!({ "type": "FeatureCollection", "features": [] }));
        geojson_source(&self.map, "indicator-areas").set_data(&empty);
        let Some(pos) = at.filter(|p| p.is_valid()) else {
            geojson_source(&self.map, "indicator-points").set_data(&empty);
            return;
        };
        let color = if inside { "#f97316" } else { "#f43f5e" };
        let points = js(json!({
            "type": "FeatureCollection",
            "features": [point_feature(pos, color, 8.5, label)],
        }));
        geojson_source(&self.map, "indicator-points").set_data(&points);
    }

    pub fn frame(&self, sectors: &[Sector]) -> bool {
        place(&self.map, sectors.iter().map(|s| s.outline.as_slice()), live_padding(&self.map))
    }

    /// Current centre of the map viewport, for keyboard-operable pin placement.
    pub fn center(&self) -> Option<Position> {
        let lng_lat = self.map.get_center();
        let lat = get(&lng_lat, "lat").ok()?.as_f64()?;
        let lon = get(&lng_lat, "lng").ok()?.as_f64()?;
        let pos = Position {
            lat,
            lon,
            accuracy_m: 0.0,
        };
        pos.is_valid().then_some(pos)
    }

    pub fn frame_indicator(&self, indicator: &MapIndicator) {
        let outline = indicator_bounds_outline(indicator);
        let _ = place(&self.map, [outline.as_slice()], live_padding(&self.map));
    }

    /// Whether all of `outlines` is on the part of the map that's showing.
    fn in_sight(&self, outlines: &[Vec<LonLat>]) -> bool {
        let bounds = self.map.bounds();
        outlines.iter().flatten().all(|at| bounds.contains(&js(json!(at))))
    }

    /// Show `sectors`, `answer` (as Echo saw them) over them and `spots`,
    /// framed on the spots and the answer, else every sector. After that the
    /// view only moves to follow what it was showing: someone who has moved
    /// the map to look elsewhere isn't pulled back.
    pub fn show(&self, sectors: &[Sector], answer: &[Sector], spots: &[Spot]) {
        let others = sectors.iter().filter(|s| !answer.iter().any(|a| a.id == s.id));
        let all = others.map(|s| (s, false)).chain(answer.iter().map(|s| (s, true)));
        sectors_source(&self.map).set_data(&collection(all));
        let spot_source: GeoJsonSource = self.map.get_source("spots").unchecked_into();
        spot_source.set_data(&spot_collection(spots));
        let mut frame: Vec<Vec<LonLat>> = spots.iter().map(|s| vec![[s.at.lon, s.at.lat]]).collect();
        frame.extend(answer.iter().map(|s| s.outline.clone()));
        if frame.is_empty() {
            frame = sectors.iter().map(|s| s.outline.clone()).collect();
        }
        let before = self.framed.replace(frame);
        let frame = self.framed.borrow();
        if before.is_empty() || (self.in_sight(&before) && !self.in_sight(&frame)) {
            place(&self.map, frame.iter().map(Vec::as_slice), standard_padding(&self.map));
        }
    }
}

/// What the Gamemaster did on a [`SectorDraw`].
pub enum DrawEvent {
    /// Finished drawing a new outline, under this Terra Draw id.
    Drawn(String),
    /// Reshaped a saved sector.
    Reshaped(i64),
    Selected(i64),
    Deselected,
}

/// The Terra Draw id of a saved sector. Terra Draw's default ids are 36
/// characters long, and it checks every id it's given against that.
fn feature_id(sector: i64) -> String {
    format!("sector-{sector:029}")
}

fn sector_of(feature: &str) -> Option<i64> {
    feature.strip_prefix("sector-")?.parse().ok()
}

/// A map the Gamemaster draws sectors on.
pub struct SectorDraw {
    draw: TerraDraw,
    listeners: Vec<Listener<dyn FnMut(JsValue, JsValue)>>,
    /// Last, so it's removed after Terra Draw has stopped.
    map: Owned,
}

impl SectorDraw {
    pub async fn open(
        container: &web_sys::HtmlElement,
        sectors: &[Sector],
        near: &[LonLat],
        on_event: impl Fn(DrawEvent) + 'static,
    ) -> Result<Self, String> {
        let modules = import(&[MAPLIBRE, TERRA_DRAW, ADAPTER]).await.map_err(describe)?;
        let [maplibre, terra, adapter] = &modules[..] else {
            return Err("the map didn't load".to_string());
        };
        let map = open_map(maplibre, container, &DARK, false).await.map_err(describe)?;
        let start = || -> Result<Self, JsValue> {
            let locate = construct(
                maplibre,
                "GeolocateControl",
                &js(json!({ "positionOptions": { "enableHighAccuracy": true } })),
            )?;
            map.add_control(&locate, "top-right");
            add_shapes(&map, "sectors")?;
            add_names(&map, &DARK)?;
            let draw = terra_draw(&map, terra, adapter)?;
            let on_event = std::rc::Rc::new(on_event);
            let finish = {
                let on_event = on_event.clone();
                Closure::<dyn FnMut(JsValue, JsValue)>::new(move |id: JsValue, context: JsValue| {
                    let Some(id) = id.as_string() else { return };
                    let mode = get(&context, "mode").ok().and_then(|m| m.as_string());
                    match (mode.as_deref(), sector_of(&id)) {
                        (Some("polygon"), _) => on_event(DrawEvent::Drawn(id)),
                        (Some("select"), Some(sector)) => on_event(DrawEvent::Reshaped(sector)),
                        _ => {}
                    }
                })
            };
            let select = {
                let on_event = on_event.clone();
                Closure::<dyn FnMut(JsValue, JsValue)>::new(move |id: JsValue, _| {
                    if let Some(sector) = id.as_string().as_deref().and_then(sector_of) {
                        on_event(DrawEvent::Selected(sector));
                    }
                })
            };
            let deselect = Closure::<dyn FnMut(JsValue, JsValue)>::new(move |_, _| on_event(DrawEvent::Deselected));
            let listeners = vec![("finish", finish), ("select", select), ("deselect", deselect)];
            for (event, listener) in &listeners {
                draw.on(event, listener.as_ref().unchecked_ref());
            }
            Ok(Self { draw, listeners, map })
        };
        let editor = start().map_err(describe)?;
        for sector in sectors {
            editor.add(sector);
        }
        editor.label(sectors);
        if sectors.is_empty() {
            place(&editor.map, [near], standard_padding(&editor.map));
        } else {
            place(&editor.map, sectors.iter().map(|s| s.outline.as_slice()), standard_padding(&editor.map));
        }
        Ok(editor)
    }

    /// Show the sectors' names.
    pub fn label(&self, sectors: &[Sector]) {
        sectors_source(&self.map).set_data(&collection(sectors.iter().map(|s| (s, false))));
    }

    /// Draw a new outline, or go back to choosing sectors.
    pub fn drawing(&self, on: bool) {
        let _ = self.draw.set_mode(if on { "polygon" } else { "select" });
    }

    /// The corners of a drawn feature, open-ended.
    pub fn outline(&self, feature: &str) -> Option<Vec<LonLat>> {
        let feature = rust(&self.draw.snapshot_feature(feature))?;
        let ring: Vec<LonLat> = serde_json::from_value(feature["geometry"]["coordinates"][0].clone()).ok()?;
        Some(ring)
    }

    pub fn sector_outline(&self, sector: i64) -> Option<Vec<LonLat>> {
        self.outline(&feature_id(sector))
    }

    /// Show a saved sector, at its layer in the stack.
    pub fn add(&self, sector: &Sector) {
        let feature = json!({
            "type": "Feature",
            "id": feature_id(sector.id),
            "geometry": polygon(&sector.outline),
            "properties": { "mode": "polygon", "stack": sector.layer },
        });
        let _ = self.draw.add_features(&js(json!([feature])));
    }

    /// Take away a feature: a saved sector, or a new outline.
    pub fn remove_feature(&self, feature: &str) {
        let _ = self.draw.remove_features(&js(json!([feature])));
    }

    pub fn remove(&self, sector: i64) {
        self.deselect(sector);
        self.remove_feature(&feature_id(sector));
    }

    /// Show the saved sectors as `sectors` has them, bottom of the stack first,
    /// with `selected` still chosen. Any other saved sector is taken away.
    pub fn restack(&self, sectors: &[Sector], selected: Option<i64>) {
        if let Some(id) = selected {
            self.deselect(id);
        }
        for feature in self.draw.snapshot().iter() {
            if let Some(id) = get(&feature, "id").ok().and_then(|id| id.as_string()) {
                if sector_of(&id).is_some() {
                    self.remove_feature(&id);
                }
            }
        }
        for sector in sectors {
            self.add(sector);
        }
        if let Some(id) = selected {
            self.select(id);
        }
    }

    /// Put a sector back as it was saved.
    pub fn reset(&self, sector: &Sector) {
        let _ = self.draw.update_feature_geometry(&feature_id(sector.id), &js(polygon(&sector.outline)));
    }

    pub fn select(&self, sector: i64) {
        let _ = self.draw.select_feature(&feature_id(sector));
    }

    pub fn deselect(&self, sector: i64) {
        let _ = self.draw.deselect_feature(&feature_id(sector));
    }
}

impl Drop for SectorDraw {
    fn drop(&mut self) {
        for (event, listener) in &self.listeners {
            self.draw.off(event, listener.as_ref().unchecked_ref());
        }
        // A throw here mustn't keep the map: it's removed when `map` drops.
        let _ = self.draw.stop();
    }
}

/// Terra Draw on `map`, choosing sectors until told to draw.
fn terra_draw(map: &Map, terra: &JsValue, adapter: &JsValue) -> Result<TerraDraw, JsValue> {
    // Under the names, so the outlines don't tint them.
    let adapter_options = js(json!({ "renderBelowLayerId": "sector-names" }));
    Reflect::set(&adapter_options, &"map".into(), map)?;
    let adapter = construct(adapter, "TerraDrawMapLibreGLAdapter", &adapter_options)?;
    let select = construct(
        terra,
        "TerraDrawSelectMode",
        &js(json!({
            "flags": {
                "polygon": {
                    "feature": {
                        "draggable": true,
                        "coordinates": { "midpoints": true, "draggable": true, "deletable": true },
                    },
                },
            },
            // A sector is only removed with its Delete button.
            "keyEvents": { "deselect": "Escape", "delete": null, "rotate": null, "scale": null },
            "styles": {
                "selectedPolygonColor": SELECTED,
                "selectedPolygonFillOpacity": 0.25,
                "selectedPolygonOutlineColor": SELECTED,
                "selectedPolygonOutlineWidth": 3,
                "selectionPointColor": SELECTED,
                "selectionPointOutlineColor": "#020617",
                "selectionPointWidth": 6,
                "midPointColor": "#e2e8f0",
                "midPointOutlineColor": "#020617",
                "midPointWidth": 4,
            },
        })),
    )?;
    let polygon = construct(
        terra,
        "TerraDrawPolygonMode",
        &js(json!({
            "pointerDistance": 30,
            "styles": {
                "fillColor": SECTOR,
                "fillOpacity": 0.12,
                "outlineColor": SECTOR,
                "outlineWidth": 2,
                "closingPointColor": DARK.answer,
                "closingPointWidth": 7,
                "closingPointOutlineColor": "#020617",
            },
        })),
    )?;
    let options = js(json!({}));
    Reflect::set(&options, &"adapter".into(), &adapter)?;
    Reflect::set(&options, &"modes".into(), &Array::of2(&select, &polygon))?;
    let draw: TerraDraw = construct(terra, "TerraDraw", &options)?.unchecked_into();
    draw.start();
    // Terra Draw gives every polygon the same sort key, and its adapter puts
    // changed features first, so the order sectors are added in doesn't last.
    // Draw them by their layer (each game's are distinct), with a new outline
    // above them all.
    let stack = js(json!(["coalesce", ["get", "stack"], 1_000_000]));
    map.set_layout_property("td-polygon", "fill-sort-key", &stack)?;
    map.set_layout_property("td-polygon-outline", "line-sort-key", &stack)?;
    draw.set_mode("select")?;
    Ok(draw)
}
