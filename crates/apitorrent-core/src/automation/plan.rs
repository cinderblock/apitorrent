//! What a rule makes of the current candidates: which match, how they rank, and what
//! should happen to each. Pure: the dry run shows this plan, and a pass carries it out.

use apitorrent_text::{Text, text};
use std::collections::HashMap;

use apitorrent_types::automation::{
    DryRunVerdict, ReleaseCandidate, RuleItemState, RuleSpec, StoredCandidate, VersionField,
};

use super::matcher::{Files, Filter};
use super::version::{self, Key};

/// A rule with its patterns compiled.
#[derive(Debug, Clone)]
pub struct Compiled {
    pub spec: RuleSpec,
    pub filter: Filter,
    pub files: Files,
    /// Chooses the alias's file.
    pub alias_file: Option<super::matcher::FileGlob>,
}

impl Compiled {
    pub fn new(spec: &RuleSpec) -> Result<Self, Text> {
        let alias_file = match spec.alias.as_ref().and_then(|a| a.file.as_deref()) {
            Some(g) if !g.trim().is_empty() => Some(super::matcher::FileGlob::compile(g)?),
            _ => None,
        };
        Ok(Self {
            filter: Filter::compile(&spec.filter)?,
            files: Files::compile(&spec.files)?,
            alias_file,
            spec: spec.clone(),
        })
    }
}

/// One matching candidate in the plan.
#[derive(Debug, Clone)]
pub struct Planned<'a> {
    pub stored: &'a StoredCandidate,
    /// 1 for the newest; `None` when unusable.
    pub rank: Option<u32>,
    pub verdict: DryRunVerdict,
    pub reason: Option<Text>,
}

/// The text a candidate's version is read from.
fn version_text(c: &ReleaseCandidate, field: VersionField) -> Option<&str> {
    match field {
        VersionField::Version => c.version.as_deref(),
        VersionField::Title => Some(c.title.as_str()),
        VersionField::Published => c.published.as_deref(),
    }
    .filter(|t| !t.trim().is_empty())
}

fn usable(s: &StoredCandidate) -> bool {
    s.has_metainfo || s.candidate.links.torrent.is_some() || s.candidate.links.magnet.is_some()
}

/// Plan `rule` over `candidates`, given what it took before (by source and candidate id).
/// Matching candidates come back newest first, unusable ones last.
pub fn plan<'a>(
    rule: &Compiled,
    candidates: &'a [StoredCandidate],
    taken: &HashMap<(String, String), RuleItemState>,
) -> Vec<Planned<'a>> {
    let order = rule.spec.order;
    let mut ranked: Vec<(Key, Option<i64>, &'a StoredCandidate)> = Vec::new();
    let mut unusable: Vec<Planned<'a>> = Vec::new();
    for s in candidates {
        if !rule.filter.is_match(&s.source, &s.candidate) {
            continue;
        }
        let reason = if usable(s) {
            match version_text(&s.candidate, order.field) {
                None => Some(match order.field {
                    VersionField::Version => text!("it has no version"),
                    VersionField::Title => text!("it has no title"),
                    VersionField::Published => text!("it has no publication date"),
                }),
                Some(text) => match version::key(order.scheme, text) {
                    Ok(key) => {
                        let published = s
                            .candidate
                            .published
                            .as_deref()
                            .and_then(version::parse_date);
                        ranked.push((key, published, s));
                        None
                    }
                    Err(e) => Some(e),
                },
            }
        } else {
            Some(text!("it has no .torrent or magnet link"))
        };
        if let Some(reason) = reason {
            unusable.push(Planned {
                stored: s,
                rank: None,
                verdict: DryRunVerdict::Unusable,
                reason: Some(reason),
            });
        }
    }
    // Newest first; equal versions by publication date, then by id, so the order is stable.
    ranked.sort_by(|a, b| {
        b.0.cmp(&a.0)
            .then_with(|| b.1.cmp(&a.1))
            .then_with(|| b.2.candidate.id.cmp(&a.2.candidate.id))
            .then_with(|| b.2.source.cmp(&a.2.source))
    });
    let keep = rule.spec.keep_latest;
    let mut out: Vec<Planned<'a>> = ranked
        .into_iter()
        .enumerate()
        .map(|(i, (_, _, s))| {
            let rank = u32::try_from(i + 1).unwrap_or(u32::MAX);
            let within = keep == 0 || rank <= keep;
            let state = taken
                .get(&(s.source.clone(), s.candidate.id.clone()))
                .copied();
            let verdict = match (state, within) {
                (Some(RuleItemState::Gone), _) => DryRunVerdict::Gone,
                (Some(RuleItemState::Active), true) => DryRunVerdict::Keep,
                (Some(RuleItemState::Active), false) => DryRunVerdict::Supersede,
                // Superseded stays superseded, even if what replaced it disappears.
                (Some(RuleItemState::Superseded), _) => DryRunVerdict::Older,
                (Some(RuleItemState::Failed) | None, true) => DryRunVerdict::Take,
                (Some(RuleItemState::Failed) | None, false) => DryRunVerdict::Older,
            };
            Planned {
                stored: s,
                rank: Some(rank),
                verdict,
                reason: None,
            }
        })
        .collect();
    out.extend(unusable);
    out
}

/// Leave the older releases alone whose torrents have a tag the rule keeps. `tags_of` gives
/// the tags on a candidate's torrent.
pub fn keep_tagged(
    rule: &RuleSpec,
    planned: &mut [Planned<'_>],
    tags_of: impl Fn(&StoredCandidate) -> Vec<String>,
) {
    if rule.keep_tagged.is_empty() {
        return;
    }
    for p in planned
        .iter_mut()
        .filter(|p| p.verdict == DryRunVerdict::Supersede)
    {
        let tags = tags_of(p.stored);
        if let Some(tag) = rule.keep_tagged.iter().find(|t| tags.contains(t)) {
            p.verdict = DryRunVerdict::Keep;
            p.reason = Some(text!("it is tagged \"{tag}\"", tag));
        }
    }
}

/// Compare for display: rank first, unranked last.
#[cfg(test)]
fn by_rank(a: &Planned<'_>, b: &Planned<'_>) -> std::cmp::Ordering {
    use std::cmp::Ordering;
    match (a.rank, b.rank) {
        (Some(x), Some(y)) => x.cmp(&y),
        (Some(_), None) => Ordering::Less,
        (None, Some(_)) => Ordering::Greater,
        (None, None) => Ordering::Equal,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use apitorrent_types::automation::{
        CandidateFilter, CandidateLinks, MatchMode, TextMatch, VersionOrder, VersionScheme,
    };

    fn stored(id: &str, version: &str, magnet: bool) -> StoredCandidate {
        StoredCandidate {
            source: "plugin:ubuntu-releases".into(),
            candidate: ReleaseCandidate {
                id: id.into(),
                title: format!("Ubuntu {version} desktop"),
                version: Some(version.into()),
                published: None,
                links: CandidateLinks {
                    magnet: magnet.then(|| "magnet:?xt=urn:btih:00".to_owned()),
                    ..CandidateLinks::default()
                },
                metadata: serde_json::Map::new(),
            },
            has_metainfo: false,
            first_seen: 0,
            last_seen: 0,
        }
    }

    fn rule(keep: u32) -> Compiled {
        Compiled::new(&RuleSpec {
            name: "ubuntu".into(),
            enabled: true,
            cleanup: None,
            filter: CandidateFilter {
                title: Some(TextMatch {
                    mode: MatchMode::Contains,
                    pattern: "desktop".into(),
                }),
                ..CandidateFilter::default()
            },
            order: VersionOrder::default(),
            keep_latest: keep,
            label: None,
            tags: Vec::new(),
            keep_tagged: Vec::new(),
            save_path: None,
            files: apitorrent_types::automation::FileSelection::default(),
            superseded: apitorrent_types::automation::SupersededAction::default(),
            paused: false,
            alias: None,
        })
        .unwrap()
    }

    fn verdicts(p: &[Planned<'_>]) -> Vec<(String, DryRunVerdict)> {
        p.iter()
            .map(|x| (x.stored.candidate.id.clone(), x.verdict))
            .collect()
    }

    #[test]
    fn keeps_the_latest_n() {
        use DryRunVerdict::{Older, Take, Unusable};
        let cands = vec![
            stored("a", "24.04.1", true),
            stored("b", "26.04", true),
            stored("c", "25.10", true),
            stored("d", "not a version", true),
            stored("e", "27.04", false),
        ];
        let p = plan(&rule(2), &cands, &HashMap::new());
        assert_eq!(
            verdicts(&p),
            vec![
                ("b".into(), Take),
                ("c".into(), Take),
                ("a".into(), Older),
                ("d".into(), Unusable),
                ("e".into(), Unusable),
            ]
        );
        assert_eq!(p[0].rank, Some(1));
        assert!(
            p[4].reason
                .as_ref()
                .map(ToString::to_string)
                .as_deref()
                .unwrap()
                .contains("link")
        );
    }

    #[test]
    fn a_newer_release_supersedes() {
        let cands = vec![stored("old", "24.04", true), stored("new", "26.04", true)];
        let taken: HashMap<_, _> = [(
            ("plugin:ubuntu-releases".to_owned(), "old".to_owned()),
            RuleItemState::Active,
        )]
        .into();
        let p = plan(&rule(1), &cands, &taken);
        assert_eq!(
            verdicts(&p),
            vec![
                ("new".into(), DryRunVerdict::Take),
                ("old".into(), DryRunVerdict::Supersede)
            ]
        );
        // Removed items are never taken again, and keep-all takes everything else.
        let taken: HashMap<_, _> = [(
            ("plugin:ubuntu-releases".to_owned(), "new".to_owned()),
            RuleItemState::Gone,
        )]
        .into();
        let p = plan(&rule(0), &cands, &taken);
        assert_eq!(
            verdicts(&p),
            vec![
                ("new".into(), DryRunVerdict::Gone),
                ("old".into(), DryRunVerdict::Take)
            ]
        );
    }

    #[test]
    fn a_tag_keeps_an_older_release() {
        let cands = vec![stored("old", "24.04", true), stored("new", "26.04", true)];
        let taken: HashMap<_, _> = [(
            ("plugin:ubuntu-releases".to_owned(), "old".to_owned()),
            RuleItemState::Active,
        )]
        .into();
        let mut r = rule(1);
        let old = |r: &Compiled, tag: &str| {
            let mut p = plan(r, &cands, &taken);
            keep_tagged(&r.spec, &mut p, |_| vec![tag.to_owned()]);
            (p[1].verdict, p[1].reason.clone())
        };
        assert_eq!(old(&r, "keep"), (DryRunVerdict::Supersede, None));
        r.spec.keep_tagged = vec!["archive".into(), "keep".into()];
        assert_eq!(old(&r, "Keep"), (DryRunVerdict::Supersede, None));
        assert_eq!(
            old(&r, "keep"),
            (
                DryRunVerdict::Keep,
                Some(text!("it is tagged \"{tag}\"", tag = "keep"))
            )
        );
    }

    #[test]
    fn dates_and_ties() {
        let mut r = rule(1);
        r.spec.order = VersionOrder {
            scheme: VersionScheme::Date,
            field: VersionField::Published,
        };
        let mut a = stored("a", "x", true);
        a.candidate.published = Some("2026-11-01T00:00:00Z".into());
        let mut b = stored("b", "x", true);
        b.candidate.published = Some("2026-11-08".into());
        let cands = vec![a, b];
        let p = plan(&r, &cands, &HashMap::new());
        assert_eq!(p[0].stored.candidate.id, "b");
        assert!(by_rank(&p[0], &p[1]).is_lt());
    }
}
