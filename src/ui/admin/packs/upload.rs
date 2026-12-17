//! Small WASM multipart upload helper for `.zip` pack import and image/font uploads.

#[cfg(feature = "hydrate")]
use crate::card_packs::LoadedPack;

#[cfg(feature = "hydrate")]
pub async fn upload_file_to_pack_endpoint(
    url: &str,
    file: web_sys::File,
) -> Result<LoadedPack, String> {
    use wasm_bindgen::JsCast;
    use wasm_bindgen_futures::JsFuture;
    use web_sys::{FormData, RequestInit, Response};

    let form = FormData::new().map_err(|_| "Could not create FormData".to_string())?;
    form.append_with_blob_and_filename("file", &file, &file.name())
        .map_err(|_| "Could not attach file to FormData".to_string())?;

    let opts = RequestInit::new();
    opts.set_method("POST");
    opts.set_body(&form);

    let window = web_sys::window().ok_or_else(|| "No browser window".to_string())?;
    let resp_val = JsFuture::from(window.fetch_with_str_and_init(url, &opts))
        .await
        .map_err(|e| format!("Network upload failed: {e:?}"))?;
    let resp: Response = resp_val
        .dyn_into()
        .map_err(|_| "Unexpected fetch response".to_string())?;

    let text_promise = resp
        .text()
        .map_err(|_| "Could not read response text".to_string())?;
    let text = JsFuture::from(text_promise)
        .await
        .map_err(|_| "Could not resolve response text".to_string())?
        .as_string()
        .unwrap_or_default();

    if !resp.ok() {
        return Err(if text.trim().is_empty() {
            format!("Upload failed (HTTP {})", resp.status())
        } else {
            text
        });
    }

    serde_json::from_str::<LoadedPack>(&text)
        .map_err(|e| format!("Could not parse server pack response: {e}"))
}
