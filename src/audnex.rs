//! Book lookup by ASIN through the audnex.us API (https://audnex.us).
//! HTTP goes through the system `curl`, the same way media work goes through ffmpeg.

use std::fmt;
use std::path::PathBuf;
use std::process::Stdio;

use serde::Deserialize;
use tokio::process::Command;

const API: &str = "https://api.audnex.us";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Region(pub &'static str);

impl Region {
    pub const ALL: &'static [Region] = &[
        Region("us"),
        Region("uk"),
        Region("ca"),
        Region("au"),
        Region("de"),
        Region("fr"),
        Region("it"),
        Region("es"),
        Region("jp"),
        Region("in"),
    ];
}

impl fmt::Display for Region {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0.to_uppercase())
    }
}

/// The parts of an audnex book record this app uses.
#[derive(Debug, Clone, Default)]
pub struct Book {
    pub asin: String,
    pub title: String,
    pub subtitle: String,
    pub authors: String,
    pub narrators: String,
    pub series: String,
    pub series_part: String,
    pub genres: String,
    pub year: String,
    pub description: String,
    pub publisher: String,
    pub language: String,
    pub image: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawBook {
    asin: Option<String>,
    title: Option<String>,
    subtitle: Option<String>,
    #[serde(default)]
    authors: Vec<Named>,
    #[serde(default)]
    narrators: Vec<Named>,
    #[serde(default)]
    genres: Vec<Genre>,
    series_primary: Option<Series>,
    release_date: Option<String>,
    description: Option<String>,
    summary: Option<String>,
    publisher_name: Option<String>,
    language: Option<String>,
    image: Option<String>,
}

#[derive(Deserialize)]
struct Named {
    name: String,
}

#[derive(Deserialize)]
struct Genre {
    name: String,
    #[serde(rename = "type", default)]
    kind: String,
}

#[derive(Deserialize)]
struct Series {
    name: Option<String>,
    position: Option<String>,
}

#[derive(Deserialize)]
struct ApiError {
    error: ApiErrorBody,
}

#[derive(Deserialize)]
struct ApiErrorBody {
    code: Option<String>,
    message: Option<String>,
}

pub fn is_valid_asin(asin: &str) -> bool {
    asin.len() == 10 && asin.chars().all(|c| c.is_ascii_alphanumeric())
}

async fn curl(args: &[&str]) -> Result<Vec<u8>, String> {
    let out = Command::new("curl")
        .args(["--silent", "--show-error", "--location", "--max-time", "30"])
        .args(args)
        .stdin(Stdio::null())
        .output()
        .await
        .map_err(|e| format!("could not run curl: {e}"))?;
    if out.status.success() {
        Ok(out.stdout)
    } else {
        Err(String::from_utf8_lossy(&out.stderr).trim().to_string())
    }
}

pub async fn fetch_book(asin: String, region: Region) -> Result<Book, String> {
    let asin = asin.trim().to_ascii_uppercase();
    if !is_valid_asin(&asin) {
        return Err(format!("“{asin}” doesn't look like an ASIN (10 letters/digits)."));
    }
    let url = format!("{API}/books/{asin}?region={}", region.0);
    let body = curl(&[&url]).await?;

    if let Ok(err) = serde_json::from_slice::<ApiError>(&body) {
        return Err(match (err.error.code.as_deref(), err.error.message) {
            (Some("REGION_UNAVAILABLE"), _) => {
                format!("{asin} isn't available in the {} region — try another region.", region)
            }
            (Some("NOT_FOUND"), _) => format!("No book found for ASIN {asin}."),
            (_, Some(m)) => m,
            (Some(c), None) => c.to_string(),
            (None, None) => "audnex returned an error".into(),
        });
    }
    let raw: RawBook = serde_json::from_slice(&body)
        .map_err(|e| format!("Unexpected response from audnex: {e}"))?;
    Ok(convert(raw, asin))
}

fn convert(raw: RawBook, asin: String) -> Book {
    let join = |v: &[Named]| v.iter().map(|n| n.name.trim()).collect::<Vec<_>>().join(", ");
    let genres: Vec<&str> = raw
        .genres
        .iter()
        .filter(|g| g.kind == "genre" || g.kind.is_empty())
        .map(|g| g.name.as_str())
        .collect();
    let description = raw
        .summary
        .as_deref()
        .map(html_to_text)
        .filter(|s| !s.is_empty())
        .or(raw.description)
        .unwrap_or_default();
    let (series, series_part) = raw
        .series_primary
        .map(|s| (s.name.unwrap_or_default(), s.position.unwrap_or_default()))
        .unwrap_or_default();
    Book {
        asin: raw.asin.unwrap_or(asin),
        title: raw.title.unwrap_or_default(),
        subtitle: raw.subtitle.unwrap_or_default(),
        authors: join(&raw.authors),
        narrators: join(&raw.narrators),
        series,
        series_part,
        genres: genres.join(", "),
        year: raw.release_date.unwrap_or_default().chars().take(4).collect(),
        description,
        publisher: raw.publisher_name.unwrap_or_default(),
        language: raw.language.unwrap_or_default(),
        image: raw.image.filter(|s| !s.is_empty()),
    }
}

/// Downloads the cover image to a temp file.
pub async fn fetch_cover(url: String) -> Result<PathBuf, String> {
    let ext = if url.to_ascii_lowercase().ends_with(".png") { "png" } else { "jpg" };
    let path = crate::media::temp_path(&format!("cover.{ext}"));
    let path_str = path.to_string_lossy().into_owned();
    curl(&["--fail", "--output", &path_str, &url]).await?;
    Ok(path)
}

/// Converts audnex's HTML summaries into plain text with paragraph breaks.
pub fn html_to_text(html: &str) -> String {
    let mut out = String::with_capacity(html.len());
    let mut chars = html.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '<' {
            let mut tag = String::new();
            for t in chars.by_ref() {
                if t == '>' {
                    break;
                }
                tag.push(t);
            }
            let name: String = tag
                .trim_start_matches('/')
                .chars()
                .take_while(|c| c.is_ascii_alphanumeric())
                .collect::<String>()
                .to_ascii_lowercase();
            match name.as_str() {
                "br" => out.push('\n'),
                "p" | "div" | "li" if tag.starts_with('/') => out.push_str("\n\n"),
                "li" => out.push_str("• "),
                _ => {}
            }
        } else if c == '&' {
            let mut ent = String::new();
            while let Some(&n) = chars.peek() {
                if n == ';' || ent.len() > 8 {
                    break;
                }
                ent.push(n);
                chars.next();
            }
            if chars.peek() == Some(&';') {
                chars.next();
                out.push_str(&decode_entity(&ent).unwrap_or_else(|| format!("&{ent};")));
            } else {
                out.push('&');
                out.push_str(&ent);
            }
        } else {
            out.push(c);
        }
    }
    // Collapse runs of blank lines and trim each line.
    let mut result = String::new();
    let mut blank = 0;
    for line in out.lines().map(|l| l.split_whitespace().collect::<Vec<_>>().join(" ")) {
        if line.is_empty() {
            blank += 1;
            continue;
        }
        if !result.is_empty() {
            result.push_str(if blank > 0 { "\n\n" } else { "\n" });
        }
        blank = 0;
        result.push_str(&line);
    }
    result
}

fn decode_entity(e: &str) -> Option<String> {
    Some(match e {
        "amp" => "&".into(),
        "lt" => "<".into(),
        "gt" => ">".into(),
        "quot" => "\"".into(),
        "apos" => "'".into(),
        "nbsp" => " ".into(),
        "ndash" => "–".into(),
        "mdash" => "—".into(),
        "hellip" => "…".into(),
        "rsquo" => "’".into(),
        "lsquo" => "‘".into(),
        "rdquo" => "”".into(),
        "ldquo" => "“".into(),
        _ if e.starts_with("#x") || e.starts_with("#X") => {
            char::from_u32(u32::from_str_radix(&e[2..], 16).ok()?)?.to_string()
        }
        _ if e.starts_with('#') => char::from_u32(e[1..].parse().ok()?)?.to_string(),
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn html_summary_to_text() {
        let s = html_to_text("<p><b>BEST </b><i> seller</i> &amp; more</p><p>Line<br/>two &#39;x&#39;</p>");
        assert_eq!(s, "BEST seller & more\n\nLine\ntwo 'x'");
    }

    #[test]
    fn asin_validation() {
        assert!(is_valid_asin("B08G9PRS1K"));
        assert!(!is_valid_asin("B08G9"));
        assert!(!is_valid_asin("B08G9PRS1-"));
    }

    #[test]
    fn parse_book_json() {
        let raw: RawBook = serde_json::from_str(
            r#"{"asin":"B0TEST0001","title":"T","authors":[{"asin":"x","name":"A One"},{"name":"A Two"}],
            "narrators":[{"name":"N"}],"genres":[{"asin":"1","name":"Sci-Fi","type":"genre"},{"asin":"2","name":"Space","type":"tag"}],
            "seriesPrimary":{"asin":"s","name":"Saga","position":"3"},"releaseDate":"2021-05-04T00:00:00.000Z",
            "summary":"<p>Hi</p>","image":"https://x/y.jpg"}"#,
        )
        .unwrap();
        let b = convert(raw, "B0TEST0001".into());
        assert_eq!(b.authors, "A One, A Two");
        assert_eq!(b.genres, "Sci-Fi");
        assert_eq!((b.series.as_str(), b.series_part.as_str()), ("Saga", "3"));
        assert_eq!(b.year, "2021");
        assert_eq!(b.description, "Hi");
    }
}

#[cfg(test)]
mod net_tests {
    use super::*;

    /// Hits the real API: `cargo test -- --ignored`.
    #[test]
    #[ignore]
    fn live_lookup_and_cover() {
        let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
        rt.block_on(async {
            let b = fetch_book("b08g9prs1k".into(), Region::ALL[0]).await.unwrap();
            assert_eq!(b.title, "Project Hail Mary");
            assert_eq!(b.authors, "Andy Weir");
            assert_eq!(b.narrators, "Ray Porter");
            assert_eq!(b.year, "2021");
            assert!(!b.description.contains('<'), "{}", b.description);
            eprintln!("genres={:?} series={:?} desc={:.80}…", b.genres, b.series, b.description);
            let cover = fetch_cover(b.image.unwrap()).await.unwrap();
            assert!(std::fs::metadata(&cover).unwrap().len() > 10_000);
            std::fs::remove_file(cover).unwrap();
            let err = fetch_book("B0D1F6HZ8P".into(), Region::ALL[0]).await.unwrap_err();
            eprintln!("error message: {err}");
        });
    }
}
