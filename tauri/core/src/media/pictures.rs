//! Pictures saved as GIFs: where two GIF sites keep the full-size file, and what each is called.

use reqwest::Url;

fn segments(url: &Url) -> Vec<&str> {
    url.path_segments().map(Iterator::collect).unwrap_or_default()
}

fn is_giphy(url: &Url) -> bool {
    url.host_str() == Some("i.giphy.com") || url.host_str().and_then(|h| h.strip_prefix("media")?.strip_suffix(".giphy.com")).is_some_and(|n| n.bytes().all(|b| b.is_ascii_digit()))
}

fn is_tenor(url: &Url) -> bool {
    url.host_str().and_then(|h| h.strip_prefix("media")?.strip_suffix(".tenor.com")).is_some_and(|n| n.bytes().all(|b| b.is_ascii_digit()))
}

/// Tenor's `<id>AAAA<size>`, where the last letter is the size and kind of file.
fn tenor_id(segment: &str) -> Option<&str> {
    (segment.is_ascii() && segment.len() == 16 && &segment[11..15] == "AAAA").then(|| &segment[..15])
}

/// The full-size GIF behind a preview on GIPHY or Tenor, on the same host.
pub fn original_gif(url: &Url) -> Option<Url> {
    let mut path: Vec<String> = segments(url).into_iter().map(String::from).collect();
    let last = path.pop()?;
    let stem = last.rsplit_once('.').map(|(stem, _)| stem).filter(|s| !s.is_empty())?;
    if is_giphy(url) {
        // `/media/<id>/<size>.<kind>`, or `/<id>.<kind>` on the short host.
        path.push(match path.is_empty() {
            true => format!("{stem}.gif"),
            false => "giphy.gif".into(),
        });
    } else if is_tenor(url) {
        let id = path.pop()?;
        path.extend([format!("{}C", tenor_id(&id)?), format!("{stem}.gif")]);
    } else {
        return None;
    }
    let mut original = url.clone();
    original.set_path(&path.join("/"));
    original.set_query(None);
    original.set_fragment(None);
    Some(original)
}

/// What to call a GIPHY picture, whose files all have the same few names.
pub fn picture_name(url: &Url) -> Option<String> {
    let path = segments(url);
    let id = match path.as_slice() {
        [name] => name.rsplit_once('.').map_or(*name, |(stem, _)| stem),
        [.., id, _] => id,
        [] => return None,
    };
    (is_giphy(url) && !id.is_empty()).then(|| format!("giphy-{id}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn original(url: &str) -> Option<String> {
        original_gif(&Url::parse(url).unwrap()).map(String::from)
    }

    #[test]
    fn the_full_size_gif_is_found_from_a_preview() {
        for (preview, full) in [
            ("https://media2.giphy.com/media/v1.abc/774uK11mxE3W0cjE8L/200w.webp?x=1", "https://media2.giphy.com/media/v1.abc/774uK11mxE3W0cjE8L/giphy.gif"),
            ("https://media.giphy.com/media/774uK11mxE3W0cjE8L/giphy.gif", "https://media.giphy.com/media/774uK11mxE3W0cjE8L/giphy.gif"),
            ("https://i.giphy.com/774uK11mxE3W0cjE8L.webp", "https://i.giphy.com/774uK11mxE3W0cjE8L.gif"),
            ("https://media.tenor.com/WlMtHcJhyNcAAAA1/cat-cats.webp", "https://media.tenor.com/WlMtHcJhyNcAAAAC/cat-cats.gif"),
            ("https://media1.tenor.com/m/WlMtHcJhyNcAAAAd/cat-cats.gif", "https://media1.tenor.com/m/WlMtHcJhyNcAAAAC/cat-cats.gif"),
        ] {
            assert_eq!(original(preview).as_deref(), Some(full));
        }
        for other in [
            "https://giphy.com.evil.test/media/x/200w.webp", "https://mediaevil.giphy.com/media/x/200w.webp", "https://giphy.com/gifs/cat-774uK11mxE3W0cjE8L",
            "https://media.nottenor.com/WlMtHcJhyNcAAAA1/cat.webp", "https://media.tenor.com/images/abc/cat.webp", "https://media.tenor.com/", "https://a.test/cat.webp",
        ] {
            assert_eq!(original(other), None, "{other}");
        }
    }

    #[test]
    fn a_giphy_picture_is_named_after_its_id() {
        let name = |url: &str| picture_name(&Url::parse(url).unwrap());
        for url in ["https://media2.giphy.com/media/v1.abc/774uK11mxE3W0cjE8L/200w.webp", "https://i.giphy.com/774uK11mxE3W0cjE8L.webp"] {
            assert_eq!(name(url).as_deref(), Some("giphy-774uK11mxE3W0cjE8L"));
        }
        assert_eq!((name("https://media.tenor.com/WlMtHcJhyNcAAAA1/cat-cats.webp"), name("https://a.test/cat.webp")), (None, None));
    }
}
