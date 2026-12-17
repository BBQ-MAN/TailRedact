//! 검사 → 가리기 → (선택) 이미지 변환 → 재검사를 한 흐름으로 묶는다. CLI와 GUI가 같은 경로를 쓴다.

use crate::redact::{redact_page, redact_pages, redact_unreached, save, Plan};
use crate::scrub::{scrub, ScrubOptions, ScrubStats};
use crate::{load, scan_document, Damage, Detector, Error, Limits, ScanReport, Warning};
use std::collections::BTreeSet;

/// 이미지 변환 범위. 기본은 끔(텍스트 가림만).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum RasterMode {
    #[default]
    Off,
    /// 가린 부분이 있는 쪽만.
    FindingPages,
    /// 모든 쪽.
    AllPages,
}

/// 해석하지 못한 부분이 있는 PDF를 어떻게 할지.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum DamagedPolicy {
    /// 중단(오류). 사용자가 확인하기 전에는 진행하지 않는다.
    #[default]
    Refuse,
    /// 읽은 만큼만 가리고 나머지는 그대로 둔다(놓칠 수 있음).
    Keep,
    /// 손상된 쪽을 이미지로 바꾼다(권장: 글자 층·글꼴이 사라진다). 못 읽은 부분이 눈에는 보일 수 있다.
    Image,
}

#[derive(Debug, Clone)]
pub struct JobOptions {
    pub password: Option<String>,
    pub limits: Limits,
    pub scrub: ScrubOptions,
    pub raster: RasterMode,
    pub dpi: u32,
    pub damaged: DamagedPolicy,
}

impl Default for JobOptions {
    fn default() -> Self {
        JobOptions {
            password: None,
            limits: Limits::default(),
            scrub: ScrubOptions::default(),
            raster: RasterMode::Off,
            dpi: 150,
            damaged: DamagedPolicy::Refuse,
        }
    }
}

/// 가림 대상 선택.
#[derive(Debug, Clone, Default)]
pub enum Selection {
    /// 자동 감지 전부(제외 id만 뺀다).
    #[default]
    Auto,
    /// 검토 파일처럼 사각형을 직접 지정(자동 감지·미사용 스트림 탐색을 하지 않는다).
    Plan(Plan),
}

#[derive(Debug, Default)]
pub struct Outcome {
    pub bytes: Vec<u8>,
    pub glyphs_removed: usize,
    pub rects_drawn: usize,
    pub scrub: ScrubStats,
    pub warnings: Vec<Warning>,
    /// 입력에서 못 읽은 부분(결과 파일에도 그대로 남았는지는 `damaged_after`).
    pub damaged: Vec<Damage>,
    /// 결과에서도 못 읽는 부분.
    pub damaged_after: Vec<Damage>,
    /// 이미지로 바꾼 쪽.
    pub rasterized: Vec<u32>,
    /// 이미지로 바꾸려 했으나 못 바꾼 쪽(그 쪽은 텍스트 가림 상태 또는 원래 모양으로 남음).
    pub raster_failed: Vec<u32>,
    /// 결과를 다시 열어 같은 감지기로 훑었을 때 남은 탐지 수(0이어야 한다).
    pub residual: usize,
}

impl Outcome {
    /// 개인정보를 놓쳤을 수 있는 쪽(손상 때문). 0은 쪽 밖 스트림.
    pub fn possibly_missed(&self) -> BTreeSet<u32> {
        self.damaged.iter().map(|d| d.page.unwrap_or(0)).collect()
    }
}

fn lenient(opts: &JobOptions) -> Limits {
    Limits {
        lenient: true,
        ..opts.limits.clone()
    }
}

/// PDF 바이트를 열어 감지만 한다(손상은 오류가 아니라 `damaged`로 보고한다).
pub fn inspect(bytes: &[u8], det: &dyn Detector, opts: &JobOptions) -> Result<ScanReport, Error> {
    let lim = lenient(opts);
    let doc = load(bytes, opts.password.as_deref(), &lim)?;
    scan_document(&doc, det, &lim)
}

fn missed_warning(d: &Damage) -> Warning {
    Warning {
        page: d.page,
        message: format!(
            "{}해석하지 못한 부분이 있어 개인정보를 놓쳤을 수 있습니다: {}",
            if d.unreadable {
                "쪽 전체를 읽지 못해 "
            } else {
                ""
            },
            d.message
        ),
    }
}

/// 가리기 전체 흐름. `exclude`는 가리지 않을 탐지 id(검사 결과의 `Finding::id`).
pub fn redact(
    bytes: &[u8],
    det: &dyn Detector,
    opts: &JobOptions,
    sel: &Selection,
    exclude: &BTreeSet<usize>,
) -> Result<Outcome, Error> {
    let lim = lenient(opts);
    let mut doc = load(bytes, opts.password.as_deref(), &lim)?;
    let rep = scan_document(&doc, det, &lim)?;
    if opts.damaged == DamagedPolicy::Refuse && !rep.damaged.is_empty() {
        let list: Vec<String> = rep
            .damaged
            .iter()
            .map(|d| {
                format!(
                    "쪽 {}: {}",
                    d.page.map_or("밖".into(), |p| p.to_string()),
                    d.message
                )
            })
            .collect();
        return Err(Error::Damaged(list.join(" / ")));
    }
    let mut out = Outcome {
        damaged: rep.damaged.clone(),
        ..Default::default()
    };
    out.warnings.extend(rep.warnings.iter().cloned());
    out.warnings.extend(rep.damaged.iter().map(missed_warning));

    let auto = matches!(sel, Selection::Auto);
    let plan: Plan = match sel {
        Selection::Plan(p) => p.clone(),
        Selection::Auto => {
            let mut p = Plan::new();
            // 쪽 0(쪽 밖) 탐지는 아래 `redact_unreached`가 따로 지운다.
            for f in rep
                .findings
                .iter()
                .filter(|f| f.page > 0 && !exclude.contains(&f.id))
            {
                p.entry(f.page).or_default().extend(f.rects.iter().copied());
            }
            p
        }
    };
    let mut st = redact_pages(&mut doc, &plan, &lim)?;
    // 부분 손상 쪽은 이미지로 바꾸기 전에 읽은 앞부분만 남긴다(못 읽은 뒷부분은 결과에서 빠진다: 검사하지 못한 내용을 싣지 않기 위해).
    let image_damaged = opts.damaged == DamagedPolicy::Image;
    let pages = doc.get_pages();
    let damaged_pages: BTreeSet<u32> = rep.damaged.iter().filter_map(|d| d.page).collect();
    if image_damaged {
        for d in rep.damaged.iter().filter(|d| !d.unreadable) {
            let (Some(n), Some(&pid)) = (d.page, d.page.and_then(|n| pages.get(&n))) else {
                continue;
            };
            if !plan.get(&n).is_some_and(|r| !r.is_empty()) {
                redact_page(&mut doc, n, pid, &[], &lim, &mut st)?;
            }
        }
    }
    if auto {
        let extra = redact_unreached(&mut doc, det, &lim)?;
        st.glyphs_removed += extra.glyphs_removed;
        st.rects_drawn += extra.rects_drawn;
        st.warnings.extend(extra.warnings);
    }
    out.warnings.extend(st.warnings.iter().cloned());
    out.glyphs_removed = st.glyphs_removed;
    out.rects_drawn = st.rects_drawn;
    out.scrub = scrub(&mut doc, det, &opts.scrub);

    // 이미지 변환할 쪽
    let mut want: BTreeSet<u32> = match opts.raster {
        RasterMode::Off => BTreeSet::new(),
        RasterMode::FindingPages => plan
            .iter()
            .filter(|(n, r)| **n > 0 && !r.is_empty())
            .map(|(n, _)| *n)
            .collect(),
        RasterMode::AllPages => pages.keys().copied().collect(),
    };
    if image_damaged {
        want.extend(damaged_pages.iter().copied());
    }
    if !want.is_empty() {
        #[cfg(feature = "raster")]
        {
            let list: Vec<u32> = want.iter().copied().collect();
            let r = crate::raster::rasterize_pages(&mut doc, &list, opts.dpi)?;
            out.raster_failed = r.failed.iter().map(|f| f.0).collect();
            for (n, why) in &r.failed {
                let m = if damaged_pages.contains(n) {
                    "이미지로 바꾸지 못해 원래 모양 그대로 남았습니다(손상된 쪽: 사람이 확인하세요)"
                } else {
                    "이미지로 바꾸지 못해 텍스트 가림 상태로 남았습니다"
                };
                out.warnings.push(Warning {
                    page: Some(*n),
                    message: format!("{m}: {why}"),
                });
            }
            out.warnings.extend(r.notes.iter().map(|m| Warning {
                page: None,
                message: m.clone(),
            }));
            if opts.raster == RasterMode::AllPages && r.done.len() == pages.len() {
                crate::raster::strip_document_text(&mut doc);
            }
            out.rasterized = r.done;
        }
        #[cfg(not(feature = "raster"))]
        return Err(Error::Pdf(
            "이 빌드에는 이미지 변환이 들어 있지 않습니다(raster 기능)".into(),
        ));
    }

    out.bytes = save(&mut doc)?;
    // 재검사: 결과를 다시 열어 같은 감지기로 훑는다.
    let doc2 = load(&out.bytes, None, &lim)?;
    let after = scan_document(&doc2, det, &lim)?;
    out.residual = after.findings.len();
    for d in &after.damaged {
        out.warnings.push(Warning {
            page: d.page,
            message: format!(
                "결과 파일에서도 읽지 못하는 부분이 남아 있습니다: {}",
                d.message
            ),
        });
    }
    out.damaged_after = after.damaged;
    Ok(out)
}

/// 파일이면 그 파일, 폴더면 하위의 `.pdf`를 정렬해서 모은다(심볼릭 링크는 따라가지 않는다).
pub fn collect_pdfs(p: &std::path::Path) -> std::io::Result<Vec<std::path::PathBuf>> {
    let md = std::fs::symlink_metadata(p)?;
    if md.is_file() {
        return Ok(vec![p.to_path_buf()]);
    }
    let mut out = Vec::new();
    let mut stack = vec![p.to_path_buf()];
    while let Some(d) = stack.pop() {
        for e in std::fs::read_dir(&d)? {
            let e = e?;
            let t = e.file_type()?;
            let path = e.path();
            if t.is_dir() {
                stack.push(path);
            } else if t.is_file()
                && path
                    .extension()
                    .is_some_and(|x| x.eq_ignore_ascii_case("pdf"))
            {
                out.push(path);
            }
        }
    }
    out.sort();
    Ok(out)
}

/// 임시 파일에 먼저 쓰고 이름을 바꿔 넣는다. 임시 이름은 새로 만들어지는 파일만 쓰므로
/// 이미 있는 파일·심볼릭 링크를 따라가 덮어쓰지 않는다. `dest`가 이미 있으면 교체한다(덮어쓸지는 호출 쪽이 결정).
pub fn write_atomic(dest: &std::path::Path, data: &[u8]) -> std::io::Result<()> {
    use std::io::Write;
    if let Some(d) = dest.parent().filter(|d| !d.as_os_str().is_empty()) {
        std::fs::create_dir_all(d)?;
    }
    let mut n = 0u32;
    let (tmp, mut f) = loop {
        let t = dest.with_extension(format!("pdf.{}.{n}.tmp", std::process::id()));
        match std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&t)
        {
            Ok(f) => break (t, f),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists && n < 1000 => n += 1,
            Err(e) => return Err(e),
        }
    };
    let r = f.write_all(data).and_then(|()| f.flush()).and_then(|()| {
        drop(f);
        std::fs::rename(&tmp, dest)
    });
    if r.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    r
}
