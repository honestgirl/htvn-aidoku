#![no_std]

use aidoku::{
    alloc::{string::ToString, String, Vec},
    helpers::uri::QueryParameters,
    imports::{
        html::{Document, Element},
        net::Request,
    },
    prelude::*,
    Chapter, ContentRating, DeepLinkHandler, DeepLinkResult, FilterValue, ImageRequestProvider,
    Listing, ListingProvider, Manga, MangaPageResult, MangaStatus, Page, PageContent,
    PageContext, Result, Source,
};

const BASE_URL: &str = "https://hentaivnreal.com";
const USER_AGENT: &str = "Mozilla/5.0 (iPhone; CPU iPhone OS 17_0 like Mac OS X) \
AppleWebKit/605.1.15 (KHTML, like Gecko) Version/17.0 Mobile/15E148 Safari/604.1";

// Tham số tìm kiếm chưa xác minh được từ HTML thô -> đổi tại đây nếu cần.
const SEARCH_PATH: &str = "/tim-kiem";
const SEARCH_PARAM: &str = "keyword";

struct Hentaivnreal;

// ---------------------------------------------------------------------------
// Helpers
// ---------------------------------------------------------------------------

fn fetch(url: &str) -> Result<Document> {
    Ok(Request::get(url)?
        .header("User-Agent", USER_AGENT)
        .header("Referer", BASE_URL)
        .html()?)
}

/// "/truyen/abc/chap-1?x" -> Some("abc")
fn slug_from_href(href: &str) -> Option<String> {
    let idx = href.find("/truyen/")? + "/truyen/".len();
    let rest = &href[idx..];
    let end = rest
        .find(|c| c == '/' || c == '?' || c == '#')
        .unwrap_or(rest.len());
    let slug = rest[..end].trim();
    if slug.is_empty() {
        None
    } else {
        Some(slug.to_string())
    }
}

fn between(text: &str, start: &str, ends: &[&str]) -> Option<String> {
    let from = text.find(start)? + start.len();
    let rest = &text[from..];
    let mut end = rest.len();
    for e in ends {
        if let Some(i) = rest.find(e) {
            if i < end {
                end = i;
            }
        }
    }
    let v = rest[..end].trim();
    if v.is_empty() {
        None
    } else {
        Some(v.to_string())
    }
}

fn is_noise_title(t: &str) -> bool {
    let t = t.trim();
    t.is_empty() || t.starts_with("Chap ") || t == "Oneshot" || t.starts_with("Chương ")
}

fn cover_of(el: &Element) -> Option<String> {
    let img = el.select_first("img")?;
    let src = img
        .attr("abs:data-src")
        .or_else(|| img.attr("abs:src"))
        .or_else(|| img.attr("src"))?;
    if src.is_empty() || src.contains("hidden.webp") {
        None
    } else {
        Some(src)
    }
}

// ---------------------------------------------------------------------------
// Date parsing (d/m/yyyy -> unix timestamp, giờ Việt Nam UTC+7)
// ---------------------------------------------------------------------------

fn days_from_civil(y: i64, m: i64, d: i64) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = (if y >= 0 { y } else { y - 399 }) / 400;
    let yoe = y - era * 400;
    let mp = (m + 9) % 12;
    let doy = (153 * mp + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146097 + doe - 719468
}

fn read_num(b: &[u8], mut i: usize) -> Option<(i64, usize)> {
    let start = i;
    let mut n: i64 = 0;
    while i < b.len() && b[i].is_ascii_digit() && i - start < 4 {
        n = n * 10 + (b[i] - b'0') as i64;
        i += 1;
    }
    if i == start {
        None
    } else {
        Some((n, i))
    }
}

fn parse_date(text: &str) -> Option<i64> {
    let b = text.as_bytes();
    let mut i = 0;
    while i < b.len() {
        if b[i].is_ascii_digit() {
            if let Some((d, i1)) = read_num(b, i) {
                if i1 < b.len() && b[i1] == b'/' {
                    if let Some((m, i2)) = read_num(b, i1 + 1) {
                        if i2 < b.len() && b[i2] == b'/' {
                            if let Some((y, _)) = read_num(b, i2 + 1) {
                                if (1..=31).contains(&d) && (1..=12).contains(&m) && y > 2000 {
                                    return Some(days_from_civil(y, m, d) * 86400 - 7 * 3600);
                                }
                            }
                        }
                    }
                }
                i = i1;
                continue;
            }
        }
        i += 1;
    }
    None
}

// ---------------------------------------------------------------------------
// Parsing danh sách truyện
// ---------------------------------------------------------------------------

fn parse_manga_list(html: &Document) -> Vec<Manga> {
    let mut out: Vec<Manga> = Vec::new();
    let Some(links) = html.select("a[href*=\"/truyen/\"]") else {
        return out;
    };

    for a in links {
        let href = a.attr("href").unwrap_or_default();
        if href.contains("/chap-") || href.contains('#') {
            continue;
        }
        let Some(key) = slug_from_href(&href) else {
            continue;
        };

        let title = a
            .attr("title")
            .filter(|t| !is_noise_title(t))
            .or_else(|| a.text().filter(|t| !is_noise_title(t)))
            .or_else(|| {
                a.select_first("img")
                    .and_then(|i| i.attr("alt"))
                    .filter(|t| !is_noise_title(t))
            });
        let cover = cover_of(&a);

        if let Some(existing) = out.iter_mut().find(|m| m.key == key) {
            if existing.title.is_empty() {
                if let Some(t) = title {
                    existing.title = t.trim().to_string();
                }
            }
            if existing.cover.is_none() {
                existing.cover = cover;
            }
            continue;
        }

        out.push(Manga {
            key: key.clone(),
            title: title.map(|t| t.trim().to_string()).unwrap_or_default(),
            cover,
            url: Some(format!("{}/truyen/{}", BASE_URL, key)),
            content_rating: ContentRating::NSFW,
            ..Default::default()
        });
    }

    out.retain(|m| !m.title.is_empty());
    out
}

fn page_result(url: &str) -> Result<MangaPageResult> {
    let html = fetch(url)?;
    let entries = parse_manga_list(&html);
    Ok(MangaPageResult {
        has_next_page: !entries.is_empty(),
        entries,
    })
}

fn list_url(path: &str, sort: Option<&str>, page: i32) -> String {
    let mut qs = QueryParameters::new();
    if let Some(s) = sort {
        if !s.is_empty() {
            qs.push("sort", Some(s));
        }
    }
    qs.push("page", Some(&page.to_string()));
    format!("{}{}?{}", BASE_URL, path, qs)
}

// ---------------------------------------------------------------------------
// Source
// ---------------------------------------------------------------------------

impl Source for Hentaivnreal {
    fn new() -> Self {
        Self
    }

    fn get_search_manga_list(
        &self,
        query: Option<String>,
        page: i32,
        filters: Vec<FilterValue>,
    ) -> Result<MangaPageResult> {
        let mut genre: Option<String> = None;
        let mut sort: Option<String> = None;

        for f in filters {
            if let FilterValue::Select { id, value } = f {
                match id.as_str() {
                    "genre" if !value.is_empty() => genre = Some(value),
                    "sort" if !value.is_empty() => sort = Some(value),
                    _ => {}
                }
            }
        }

        // 1) Có từ khoá -> trang tìm kiếm
        if let Some(q) = query.filter(|q| !q.trim().is_empty()) {
            let mut qs = QueryParameters::new();
            qs.push(SEARCH_PARAM, Some(q.trim()));
            qs.push("page", Some(&page.to_string()));
            let url = format!("{}{}?{}", BASE_URL, SEARCH_PATH, qs);
            return page_result(&url);
        }

        // 2) Lọc theo thể loại
        if let Some(g) = genre {
            let path = format!("/the-loai/{}", g);
            return page_result(&list_url(&path, sort.as_deref(), page));
        }

        // 3) Danh sách chung (có sắp xếp)
        page_result(&list_url("/danh-sach", sort.as_deref(), page))
    }

    fn get_manga_update(
        &self,
        mut manga: Manga,
        needs_details: bool,
        needs_chapters: bool,
    ) -> Result<Manga> {
        let url = format!("{}/truyen/{}", BASE_URL, manga.key);
        let html = fetch(&url)?;

        if needs_details {
            if let Some(t) = html
                .select_first("h1")
                .and_then(|h| h.text())
                .map(|t| t.trim().to_string())
                .filter(|t| !t.is_empty())
            {
                manga.title = t;
            }

            manga.cover = html
                .select_first("meta[property=\"og:image\"]")
                .and_then(|m| m.attr("content"))
                .filter(|c| !c.is_empty() && !c.contains("hidden.webp"))
                .or_else(|| {
                    html.select("img")
                        .and_then(|imgs| {
                            imgs.into_iter()
                                .filter_map(|i| i.attr("abs:src"))
                                .find(|s| s.contains("/story-images/") || s.contains("/manga-posters/"))
                        })
                })
                .or(manga.cover);

            let body = html
                .select_first("body")
                .and_then(|b| b.text())
                .unwrap_or_default();

            let labels = [
                "Tên Khác:",
                "Nhóm dịch:",
                "Thể Loại:",
                "Tình Trạng:",
                "Lượt xem:",
                "Nội dung:",
                "Update:",
                "DANH SÁCH CHƯƠNG",
            ];

            // Nhóm dịch -> tác giả/scanlator
            if let Some(group) = between(&body, "Nhóm dịch:", &labels) {
                manga.authors = Some(aidoku::alloc::vec![group]);
            }

            // Mô tả
            manga.description = between(
                &body,
                "Nội dung:",
                &["DANH SÁCH CHƯƠNG", "Update:", "Bình luận", "Có thể bạn thích"],
            )
            .or_else(|| {
                html.select_first("meta[property=\"og:description\"]")
                    .and_then(|m| m.attr("content"))
            });

            // Thể loại: chỉ lấy link có text nằm giữa "Thể Loại:" và "Tình Trạng:"
            let genre_section = between(&body, "Thể Loại:", &labels).unwrap_or_default();
            let mut tags: Vec<String> = Vec::new();
            if let Some(links) = html.select("a[href*=\"/the-loai/\"]") {
                for l in links {
                    let Some(name) = l.text().map(|t| t.trim().to_string()) else {
                        continue;
                    };
                    if name.is_empty() || !genre_section.contains(name.as_str()) {
                        continue;
                    }
                    if !tags.contains(&name) {
                        tags.push(name);
                    }
                }
            }
            if !tags.is_empty() {
                manga.tags = Some(tags);
            }

            // Tình trạng
            let status = between(&body, "Tình Trạng:", &labels).unwrap_or_default();
            manga.status = if status.contains("Hoàn thành") || status.contains("Hoàn Thành") {
                MangaStatus::Completed
            } else if status.contains("Đang tiến hành") {
                MangaStatus::Ongoing
            } else if status.contains("Tạm ngưng") || status.contains("Tạm dừng") {
                MangaStatus::Hiatus
            } else {
                MangaStatus::Unknown
            };

            manga.url = Some(url.clone());
            manga.content_rating = ContentRating::NSFW;
        }

        if needs_chapters {
            manga.chapters = Some(parse_chapters(&html, &manga.key));
        }

        Ok(manga)
    }

    fn get_page_list(&self, manga: Manga, chapter: Chapter) -> Result<Vec<Page>> {
        let url = chapter
            .url
            .clone()
            .unwrap_or_else(|| format!("{}/truyen/{}/{}", BASE_URL, manga.key, chapter.key));
        let html = fetch(&url)?;

        let mut urls: Vec<String> = Vec::new();
        if let Some(imgs) = html.select("img") {
            for img in imgs {
                let src = img
                    .attr("abs:data-src")
                    .filter(|s| !s.is_empty())
                    .or_else(|| img.attr("abs:src"));
                let Some(src) = src else { continue };
                if src.contains("/manga-images/") && !urls.contains(&src) {
                    urls.push(src);
                }
            }
        }

        Ok(urls
            .into_iter()
            .map(|u| Page {
                content: PageContent::url(u),
                ..Default::default()
            })
            .collect())
    }
}

fn parse_chapters(html: &Document, manga_key: &str) -> Vec<Chapter> {
    let mut chapters: Vec<Chapter> = Vec::new();
    let prefix = format!("/truyen/{}/", manga_key);

    let Some(links) = html.select("a[href*=\"/chap-\"]") else {
        return chapters;
    };

    for a in links {
        let href = a.attr("href").unwrap_or_default();
        let Some(pos) = href.find(prefix.as_str()) else {
            continue;
        };
        let key = href[pos + prefix.len()..]
            .split(|c| c == '/' || c == '?' || c == '#')
            .next()
            .unwrap_or("")
            .to_string();
        if !key.starts_with("chap-") {
            continue;
        }

        // Ngày đăng: tìm trong hàng chứa link (tối đa 3 cấp cha)
        let mut date: Option<i64> = None;
        let mut cur = a.parent();
        for _ in 0..3 {
            let Some(el) = cur else { break };
            if let Some(d) = el.text().and_then(|t| parse_date(&t)) {
                date = Some(d);
                break;
            }
            cur = el.parent();
        }

        if let Some(existing) = chapters.iter_mut().find(|c| c.key == key) {
            if existing.date_uploaded.is_none() {
                existing.date_uploaded = date;
            }
            continue;
        }

        let number: Option<f32> = key
            .trim_start_matches("chap-")
            .replace('-', ".")
            .parse::<f32>()
            .ok();

        let title = a
            .text()
            .map(|t| t.trim().to_string())
            .filter(|t| !t.is_empty());

        chapters.push(Chapter {
            key: key.clone(),
            title,
            chapter_number: number,
            date_uploaded: date,
            url: Some(format!("{}/truyen/{}/{}", BASE_URL, manga_key, key)),
            language: Some("vi".to_string()),
            ..Default::default()
        });
    }

    // Mới nhất trước
    chapters.sort_by(|a, b| {
        b.chapter_number
            .partial_cmp(&a.chapter_number)
            .unwrap_or(core::cmp::Ordering::Equal)
    });
    chapters
}

impl ListingProvider for Hentaivnreal {
    fn get_manga_list(&self, listing: Listing, page: i32) -> Result<MangaPageResult> {
        let sort = match listing.id.as_str() {
            "viewed-day" | "viewed-week" | "viewed-month" | "most-viewed" => {
                Some(listing.id.as_str())
            }
            _ => None,
        };
        page_result(&list_url("/danh-sach", sort, page))
    }
}

impl DeepLinkHandler for Hentaivnreal {
    fn handle_deep_link(&self, url: String) -> Result<Option<DeepLinkResult>> {
        let Some(manga_key) = slug_from_href(&url) else {
            return Ok(None);
        };
        if let Some(pos) = url.find("/chap-") {
            let key: String = url[pos + 1..]
                .split(|c| c == '/' || c == '?' || c == '#')
                .next()
                .unwrap_or("")
                .to_string();
            return Ok(Some(DeepLinkResult::Chapter { manga_key, key }));
        }
        Ok(Some(DeepLinkResult::Manga { key: manga_key }))
    }
}

impl ImageRequestProvider for Hentaivnreal {
    fn get_image_request(&self, url: String, _context: Option<PageContext>) -> Result<Request> {
        Ok(Request::get(url)?
            .header("Referer", BASE_URL)
            .header("User-Agent", USER_AGENT))
    }
}

register_source!(
    Hentaivnreal,
    ListingProvider,
    DeepLinkHandler,
    ImageRequestProvider
);
