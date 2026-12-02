use crate::ytm::{QUICK_PICKS, Section};
use std::collections::{HashMap, HashSet};

pub fn arrange(sections: &mut [Section], order: &[String]) {
    if let Some(at) = sections.iter().position(|section| section.title == QUICK_PICKS) {
        sections[..=at].rotate_right(1);
    }
    if !order.is_empty() {
        let ranks: HashMap<_, _> = order.iter().enumerate().map(|(rank, title)| (title.as_str(), rank)).collect();
        sections.sort_by_key(|section| ranks.get(section.title.as_str()).copied().unwrap_or(usize::MAX));
    }
}

pub fn titles(sections: &[Section]) -> Vec<String> {
    let mut seen = HashSet::new();
    sections
        .iter()
        .filter(|section| seen.insert(&section.title))
        .map(|section| section.title.clone())
        .collect()
}

pub fn remember(previous: &[String], visible: Vec<String>) -> Vec<String> {
    let shown: HashSet<_> = visible.iter().map(String::as_str).collect();
    let mut reordered = visible.iter();
    let mut saved: Vec<_> = previous
        .iter()
        .filter_map(|title| {
            if shown.contains(title.as_str()) {
                reordered.next()
            } else {
                Some(title)
            }
        })
        .cloned()
        .collect();
    saved.extend(reordered.cloned());
    saved
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ytm::Layout;

    #[test]
    fn saved_order_pins_quick_picks_where_chosen_and_keeps_new_shelves_in_feed_order() {
        let shelf = |title: &str| Section {
            title: title.to_owned(),
            layout: Layout::Cards,
            items: vec![],
            all: None,
            brief: None,
        };
        let mut sections = [shelf("Trending"), shelf(QUICK_PICKS), shelf("Albums"), shelf("Radio")];
        arrange(&mut sections, &[]);
        assert_eq!(titles(&sections), [QUICK_PICKS, "Trending", "Albums", "Radio"]);
        arrange(&mut sections, &["Radio".into(), "Missing today".into(), QUICK_PICKS.into()]);
        assert_eq!(titles(&sections), ["Radio", QUICK_PICKS, "Trending", "Albums"]);
    }

    #[test]
    fn reordering_visible_shelves_keeps_positions_for_temporarily_missing_shelves() {
        let previous = [QUICK_PICKS.into(), "Albums".into(), "Radio".into()];
        let visible = vec!["Radio".into(), QUICK_PICKS.into(), "Trending".into()];
        assert_eq!(remember(&previous, visible), ["Radio", "Albums", QUICK_PICKS, "Trending"]);
    }
}
