//! SubSource response models, decoded defensively from JSON.
//!
//! The public documentation lists endpoints but not response schemas, so
//! field names follow observed responses and alternatives are accepted.
//! Anything without a usable identifier is rejected.

use serde_json::Value;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TitleKind {
    Movie,
    Series,
    Other,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TitleResult {
    pub id: u64,
    pub title: String,
    pub kind: TitleKind,
    pub season: Option<u32>,
    pub year: Option<u16>,
    pub alternative_titles: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SubtitleInfo {
    pub id: u64,
    pub language: Option<String>,
    pub release_names: Vec<String>,
    pub hearing_impaired: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Page<T> {
    pub items: Vec<T>,
    pub total_pages: Option<u32>,
}

fn first<'a>(v: &'a Value, keys: &[&str]) -> Option<&'a Value> {
    keys.iter().find_map(|k| v.get(*k)).filter(|x| !x.is_null())
}

fn number(v: &Value) -> Option<u64> {
    v.as_u64().or_else(|| v.as_str()?.trim().parse().ok())
}

fn strings(v: Option<&Value>) -> Vec<String> {
    match v {
        Some(Value::String(s)) => s
            .lines()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
            .collect(),
        Some(Value::Array(items)) => items
            .iter()
            .filter_map(|x| {
                x.as_str()
                    .map(str::to_owned)
                    .or_else(|| x.get("title")?.as_str().map(str::to_owned))
            })
            .filter(|s| !s.trim().is_empty())
            .collect(),
        _ => Vec::new(),
    }
}

/// The list inside a response: `{"data": [...]}` or a bare array.
pub fn data_array(v: &Value) -> Option<&Vec<Value>> {
    v.get("data")
        .and_then(Value::as_array)
        .or_else(|| v.as_array())
}

pub fn parse_title(v: &Value) -> Option<TitleResult> {
    let id = number(first(v, &["movieId", "id"])?)?;
    let title = first(v, &["title", "name"])?.as_str()?.trim().to_owned();
    if id == 0 || title.is_empty() {
        return None;
    }
    let kind = match first(v, &["type", "kind"])
        .and_then(Value::as_str)
        .map(str::to_ascii_lowercase)
        .as_deref()
    {
        Some("movie" | "film") => TitleKind::Movie,
        Some("tvseries" | "tv" | "series" | "tv_series" | "tvshow" | "show" | "anime") => {
            TitleKind::Series
        }
        _ => TitleKind::Other,
    };
    Some(TitleResult {
        id,
        title,
        kind,
        season: first(v, &["season", "seasonNumber"])
            .and_then(number)
            .and_then(|s| u32::try_from(s).ok()),
        year: first(v, &["releaseYear", "year"])
            .and_then(number)
            .and_then(|y| u16::try_from(y).ok()),
        alternative_titles: strings(first(
            v,
            &["alternativeTitles", "alternateTitles", "aka", "aliases"],
        )),
    })
}

pub fn parse_subtitle(v: &Value) -> Option<SubtitleInfo> {
    let id = number(first(v, &["subtitleId", "id"])?)?;
    if id == 0 {
        return None;
    }
    let mut release_names = strings(first(v, &["releaseInfo", "releaseInfos", "release_info"]));
    release_names.extend(strings(first(v, &["releaseName", "release"])));
    Some(SubtitleInfo {
        id,
        language: first(v, &["language", "lang"])
            .and_then(Value::as_str)
            .map(str::to_owned),
        release_names,
        hearing_impaired: first(v, &["hearingImpaired", "hi"])
            .is_some_and(|x| x.as_bool().unwrap_or(false) || x.as_u64() == Some(1)),
    })
}

pub fn total_pages(v: &Value) -> Option<u32> {
    let p = v.get("pagination").unwrap_or(v);
    first(p, &["pages", "totalPages", "total_pages", "lastPage"])
        .and_then(number)
        .and_then(|n| u32::try_from(n).ok())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn parses_titles() {
        let v = json!({"success": true, "data": [
            {"movieId": 123, "title": "Modern Family", "type": "tvseries", "season": 1, "releaseYear": 2009},
            {"id": "77", "title": "Inception", "type": "movie", "alternativeTitles": ["Origen"]},
            {"movieId": 0, "title": "bad"},
            {"title": "no id"}
        ]});
        let items: Vec<_> = data_array(&v)
            .unwrap()
            .iter()
            .filter_map(parse_title)
            .collect();
        assert_eq!(items.len(), 2);
        assert_eq!(
            items[0],
            TitleResult {
                id: 123,
                title: "Modern Family".into(),
                kind: TitleKind::Series,
                season: Some(1),
                year: Some(2009),
                alternative_titles: vec![]
            }
        );
        assert_eq!(items[1].alternative_titles, ["Origen"]);
        assert_eq!(items[1].kind, TitleKind::Movie);
    }

    #[test]
    fn parses_subtitles_and_pagination() {
        let v = json!({"data": [
            {"subtitleId": 9, "language": "indonesian", "releaseInfo": ["Modern.Family.S01E02.720p", "S01E02.HDTV"], "hearingImpaired": 1},
            {"subtitleId": 10, "releaseInfo": "Line one\nLine two"}
        ], "pagination": {"page": 1, "pages": 3}});
        let items: Vec<_> = data_array(&v)
            .unwrap()
            .iter()
            .filter_map(parse_subtitle)
            .collect();
        assert_eq!(items[0].release_names.len(), 2);
        assert!(items[0].hearing_impaired);
        assert_eq!(items[1].release_names, ["Line one", "Line two"]);
        assert_eq!(total_pages(&v), Some(3));
    }
}
