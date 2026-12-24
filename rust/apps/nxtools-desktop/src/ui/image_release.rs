//! Frees decoded images completely: removing an asset only clears its cache entry, while the
//! textures stay in the window atlas until the image itself is dropped.

use std::path::PathBuf;
use std::sync::Arc;

use gpui_kit::{App, ImageSource, ImgResourceLoader, RenderImage};

/// `App::drop_image` skips a window that is being updated; deferred work runs after the update,
/// when every window is reachable again.
pub(crate) fn drop_images_deferred(images: Vec<Arc<RenderImage>>, cx: &mut App) {
    if images.is_empty() {
        return;
    }
    cx.defer(move |cx| {
        for image in images {
            cx.drop_image(image, None);
        }
    });
}

/// Frees an image that was shown through its file path.
pub(crate) fn release_image_file(path: PathBuf, cx: &mut App) {
    let source = ImageSource::from(path);
    let decoded = match &source {
        ImageSource::Resource(resource) => cx
            .fetch_asset::<ImgResourceLoader>(resource)
            .and_then(Result::ok),
        _ => None,
    };
    source.remove_asset(cx);
    drop_images_deferred(decoded.into_iter().collect(), cx);
}
