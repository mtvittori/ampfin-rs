//! Folds the server's artist list into one entry per real artist. Jellyfin often has the
//! same artist several times ("Florence + The Machine" and "Florence + the Machine") and
//! combined credits as artists of their own ("David Guetta feat. Sia"). The rules are
//! applied on top of the server data: nothing on the server changes. Same rules as the
//! iOS/Mac app, so both show the same artists and name the iPod's folders the same way.

use crate::models::ArtistItem;
use regex::Regex;
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::sync::OnceLock;
use unicode_normalization::{char::is_combining_mark, UnicodeNormalization};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MergeRules {
    /// Same name apart from case, accents or a trailing "(…)": one artist.
    pub auto_merge_duplicates: bool,
    /// "A feat. B", "A, B": the albums go under A and B, and the combined entry disappears.
    pub split_credits: bool,
    /// Effective merges (backup + local edits): key of the merged artist → key of the artist it joins.
    pub manual: HashMap<String, String>,
    /// Local overrides made on Linux so a library refresh from the iOS/Mac backup never wipes them.
    #[serde(default)]
    pub local_auto_merge: Option<bool>,
    #[serde(default)]
    pub local_split_credits: Option<bool>,
    #[serde(default)]
    pub local_adds: HashMap<String, String>,
    #[serde(default)]
    pub local_removes: HashSet<String>,
}

impl Default for MergeRules {
    fn default() -> Self {
        MergeRules {
            auto_merge_duplicates: true,
            split_credits: true,
            manual: HashMap::new(),
            local_auto_merge: None,
            local_split_credits: None,
            local_adds: HashMap::new(),
            local_removes: HashSet::new(),
        }
    }
}

impl MergeRules {
    fn path() -> std::path::PathBuf {
        crate::config::config_dir().join("merge.json")
    }

    pub fn load() -> MergeRules {
        std::fs::read(Self::path()).ok().and_then(|d| serde_json::from_slice(&d).ok()).unwrap_or_default()
    }

    pub fn save(&self) {
        let _ = crate::config::write_atomic(&Self::path(), &serde_json::to_vec_pretty(self).unwrap_or_default());
    }

    /// Follows the chain of manual merges to the artist at the end.
    pub fn resolve(&self, key: &str) -> String {
        let mut current = key.to_string();
        let mut seen = HashSet::from([current.clone()]);
        while let Some(next) = self.manual.get(&current) {
            if !seen.insert(next.clone()) {
                break;
            }
            current = next.clone();
        }
        current
    }

    /// Whether `key` takes part in a manual merge, on either side.
    pub fn is_manual(&self, key: &str) -> bool {
        self.manual.contains_key(key) || self.manual.values().any(|v| v == key)
    }

    pub fn set_auto_merge(&mut self, on: bool) {
        self.auto_merge_duplicates = on;
        self.local_auto_merge = Some(on);
    }

    pub fn set_split_credits(&mut self, on: bool) {
        self.split_credits = on;
        self.local_split_credits = Some(on);
    }

    /// Merges `others` into `main` (matching `ArtistMergeStore.merge(_:into:)`).
    pub fn merge_artists(&mut self, others: &[&ArtistItem], main: &ArtistItem) {
        let root = self.resolve(&key(&main.name));
        for artist in others {
            for name in artist.names() {
                let k = key(name);
                if k != root {
                    self.manual.insert(k.clone(), root.clone());
                    self.local_adds.insert(k.clone(), root.clone());
                    self.local_removes.remove(&k);
                }
            }
        }
    }

    /// Separates an entire manual group rooted at `root`.
    pub fn separate_group(&mut self, root: &str) {
        let to_remove: Vec<String> = self
            .manual
            .keys()
            .filter(|k| self.resolve(k) == root)
            .cloned()
            .collect();
        for k in to_remove {
            self.manual.remove(&k);
            self.local_adds.remove(&k);
            self.local_removes.insert(k);
        }
    }

    /// Groups manual merges by resolved root key, sorted by root and members.
    pub fn manual_groups(&self) -> Vec<(String, Vec<String>)> {
        let mut by_root: HashMap<String, Vec<String>> = HashMap::new();
        for k in self.manual.keys() {
            let root = self.resolve(k);
            if k != &root {
                by_root.entry(root).or_default().push(k.clone());
            }
        }
        let mut out: Vec<(String, Vec<String>)> = by_root
            .into_iter()
            .map(|(root, mut members)| {
                members.sort();
                (root, members)
            })
            .collect();
        out.sort_by(|a, b| a.0.cmp(&b.0));
        out
    }

    /// Applies the iOS/Mac server backup while keeping any local Linux overrides intact.
    pub fn apply_server_backup(&mut self, auto_dup: Option<bool>, split: Option<bool>, manual: &[(String, String)]) {
        if let Some(on) = self.local_auto_merge.or(auto_dup) {
            self.auto_merge_duplicates = on;
        }
        if let Some(on) = self.local_split_credits.or(split) {
            self.split_credits = on;
        }
        let mut merged: HashMap<String, String> = manual.iter().cloned().collect();
        for k in &self.local_removes {
            merged.remove(k);
        }
        for (k, v) in &self.local_adds {
            merged.insert(k.clone(), v.clone());
        }
        self.manual = merged;
    }
}

fn trailing_bracket() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"\s*[\(\[][^\)\]]*[\)\]]\s*$").unwrap())
}

fn spaces() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"\s+").unwrap())
}

fn strong_split() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"(?i)\s*(?:,|;|\s/\s|\s(?:feat\.?|ft\.?|featuring|with)\s)\s*").unwrap())
}

fn weak_split() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"(?i)\s+(?:&|x|and|e)\s+").unwrap())
}

/// Comparison key: case, accents, spaces and a trailing "(…)" or "[…]" don't count.
pub fn key(name: &str) -> String {
    let folded: String = name.nfkd().filter(|c| !is_combining_mark(*c)).collect::<String>().to_lowercase();
    let key = trailing_bracket().replace(&folded, "");
    let key = spaces().replace_all(&key, " ");
    let mut key = key.trim_matches(|c: char| c == ' ' || c == '\t').to_string();
    // Library-style "Neighbourhood, The" is "The Neighbourhood".
    if let Some(rest) = key.strip_suffix(", the") {
        key = format!("the {rest}");
    }
    if key.is_empty() {
        name.to_string()
    } else {
        key
    }
}

fn split(text: &str, by: &Regex) -> Vec<String> {
    by.split(text).map(|p| p.trim().to_string()).filter(|p| !p.is_empty()).collect()
}

/// The artists inside a combined credit, or nothing when it isn't one. "feat.", commas,
/// semicolons and " / " always split; "&", " x " and " and " only when the first half is a
/// known artist and the rest isn't a band suffix like "& The Six".
pub fn credit_parts(name: &str, is_known: &dyn Fn(&str) -> bool) -> Vec<String> {
    let mut parts = Vec::new();
    for part in split(name, strong_split()) {
        let pieces = split(&part, weak_split());
        let band_suffix = pieces.iter().skip(1).any(|p| p.to_lowercase().starts_with("the "));
        if pieces.len() > 1 && is_known(&pieces[0]) && !band_suffix {
            parts.extend(pieces);
        } else {
            parts.push(part);
        }
    }
    if parts.len() > 1 {
        parts
    } else {
        Vec::new()
    }
}

/// The artist list after the rules, with lookups by name.
#[derive(Debug, Clone, Default)]
pub struct ArtistIndex {
    pub artists: Vec<ArtistItem>,
    by_name: HashMap<String, usize>,
    by_key: HashMap<String, usize>,
}

impl ArtistIndex {
    /// The artist a name belongs to: exact name first, then the comparison key.
    pub fn named(&self, name: &str) -> Option<&ArtistItem> {
        self.by_name.get(name).or_else(|| self.by_key.get(&key(name))).map(|&i| &self.artists[i])
    }

    pub fn new(raw: &[ArtistItem], rules: &MergeRules) -> ArtistIndex {
        // 1. Group: by key when merging duplicates, by exact name otherwise; manual merges
        //    always group by the artist at the end of the chain.
        let group_of = |name: &str| -> String {
            let k = key(name);
            if rules.is_manual(&k) {
                return rules.resolve(&k);
            }
            if rules.auto_merge_duplicates {
                k
            } else {
                format!("={name}")
            }
        };
        let mut order: Vec<String> = Vec::new();
        let mut members: HashMap<String, Vec<&ArtistItem>> = HashMap::new();
        for artist in raw {
            let g = group_of(&artist.name);
            if !members.contains_key(&g) {
                order.push(g.clone());
            }
            members.entry(g).or_default().push(artist);
        }

        // 2. Combined credits whose first artist exists on its own are dropped: their
        //    albums show up under each artist they name.
        let known: HashSet<String> = raw.iter().map(|a| key(&a.name)).collect();
        if rules.split_credits {
            for g in &order {
                let Some(group) = members.get(g) else { continue };
                if group.len() != 1 || rules.is_manual(&key(&group[0].name)) {
                    continue;
                }
                let parts = credit_parts(&group[0].name, &|n| known.contains(&key(n)));
                if parts.first().is_some_and(|first| known.contains(&key(first))) {
                    members.remove(g);
                }
            }
        }

        // 3. One entry per group: the photo from the member that has the best one, the name
        //    everybody agrees on, genres pooled.
        let mut artists: Vec<ArtistItem> = Vec::new();
        for g in &order {
            let Some(group) = members.get(g) else { continue };
            let first = group[0];
            if group.len() == 1 {
                artists.push(first.clone());
                continue;
            }
            let photo = group
                .iter()
                .find(|a| a.backdrop_image_tags.as_ref().is_some_and(|t| !t.is_empty()))
                .or_else(|| group.iter().find(|a| a.has_photo()))
                .unwrap_or(&first);
            // A manual merge is named after the artist chosen as main; otherwise the most
            // common spelling wins, the shorter one on a tie.
            let root_name =
                if rules.is_manual(g) { group.iter().find(|a| &key(&a.name) == g).map(|a| a.name.clone()) } else { None };
            let mut counts: Vec<(&str, usize)> = Vec::new();
            for a in group {
                match counts.iter_mut().find(|(n, _)| *n == a.name) {
                    Some(entry) => entry.1 += 1,
                    None => counts.push((&a.name, 1)),
                }
            }
            let common = counts
                .iter()
                .max_by(|a, b| a.1.cmp(&b.1).then(b.0.chars().count().cmp(&a.0.chars().count())))
                .map(|(n, _)| n.to_string());
            let name = root_name.or(common).unwrap_or_else(|| first.name.clone());
            let mut genres: Vec<String> = Vec::new();
            for genre in group.iter().flat_map(|a| a.genres.iter().flatten()) {
                if !genres.contains(genre) {
                    genres.push(genre.clone());
                }
            }
            let mut names: Vec<String> = group.iter().map(|a| a.name.clone()).collect();
            names.sort();
            names.dedup();
            artists.push(ArtistItem {
                id: photo.id.clone(),
                name,
                genres: if genres.is_empty() { None } else { Some(genres) },
                image_tags: photo.image_tags.clone(),
                backdrop_image_tags: photo.backdrop_image_tags.clone(),
                merged_names: Some(names),
            });
        }

        let mut by_name = HashMap::new();
        let mut by_key = HashMap::new();
        for (i, artist) in artists.iter().enumerate() {
            for name in artist.names() {
                by_name.insert(name.to_string(), i);
                by_key.entry(key(name)).or_insert(i);
            }
        }
        ArtistIndex { artists, by_name, by_key }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn artist(id: &str, name: &str) -> ArtistItem {
        ArtistItem { id: id.into(), name: name.into(), genres: None, image_tags: None, backdrop_image_tags: None, merged_names: None }
    }

    #[test]
    fn keys() {
        assert_eq!(key("Beyoncé"), "beyonce");
        assert_eq!(key("Florence + The Machine"), key("Florence  + the Machine"));
        assert_eq!(key("Neighbourhood, The"), "the neighbourhood");
        assert_eq!(key("Queen (UK)"), "queen");
        assert_eq!(key("(  )"), "(  )");
    }

    #[test]
    fn credits() {
        let known = |n: &str| ["david guetta", "sia", "afrojack"].contains(&key(n).as_str());
        assert_eq!(credit_parts("David Guetta feat. Sia", &known), vec!["David Guetta", "Sia"]);
        assert_eq!(credit_parts("David Guetta & Afrojack", &known), vec!["David Guetta", "Afrojack"]);
        assert!(credit_parts("Daisy Jones & The Six", &known).is_empty());
        assert!(credit_parts("Simon & Garfunkel", &known).is_empty());
    }

    #[test]
    fn index() {
        let raw = vec![
            artist("1", "Florence + The Machine"),
            artist("2", "Florence + the Machine"),
            artist("3", "David Guetta"),
            artist("4", "David Guetta feat. Sia"),
            artist("5", "Sia"),
        ];
        let index = ArtistIndex::new(&raw, &MergeRules::default());
        assert_eq!(index.artists.len(), 3);
        assert_eq!(index.named("florence + the machine").unwrap().merged_names.as_ref().unwrap().len(), 2);
        assert!(index.named("David Guetta feat. Sia").is_none());
    }
}
