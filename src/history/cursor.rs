use crate::{History, HistoryNavigationQuery, HistorySessionId};

use super::base::CommandLineSearch;
use super::base::SearchDirection;
use super::base::SearchFilter;
use super::HistoryItem;
use super::SearchQuery;
use crate::Result;

/// Interface of a stateful navigation via [`HistoryNavigationQuery`].
#[derive(Debug)]
pub struct HistoryCursor {
    query: HistoryNavigationQuery,
    current: Option<HistoryItem>,
    skip_dupes: bool,
    session: Option<HistorySessionId>,
}

impl HistoryCursor {
    pub fn new(query: HistoryNavigationQuery, session: Option<HistorySessionId>) -> HistoryCursor {
        HistoryCursor {
            query,
            current: None,
            skip_dupes: true,
            session,
        }
    }

    pub(crate) fn set_skip_duplicates(&mut self, skip: bool) {
        self.skip_dupes = skip;
    }

    /// This moves the cursor backwards respecting the navigation query that is set
    /// - Results in a no-op if the cursor is at the initial point
    pub fn back(&mut self, history: &dyn History) -> Result<()> {
        self.navigate_in_direction(history, SearchDirection::Backward)
    }

    /// This moves the cursor forwards respecting the navigation-query that is set
    /// - Results in a no-op if the cursor is at the latest point
    pub fn forward(&mut self, history: &dyn History) -> Result<()> {
        self.navigate_in_direction(history, SearchDirection::Forward)
    }

    /// The filter the navigation query selects on its own, before
    /// `get_search_filter` adds the duplicate skip a step needs.
    fn get_query_filter(&self) -> SearchFilter {
        match self.query.clone() {
            HistoryNavigationQuery::Normal(_) => SearchFilter::anything(self.session),
            HistoryNavigationQuery::PrefixSearch(prefix) => {
                SearchFilter::from_text_search(CommandLineSearch::Prefix(prefix), self.session)
            }
            HistoryNavigationQuery::SubstringSearch(substring) => SearchFilter::from_text_search(
                CommandLineSearch::Substring(substring),
                self.session,
            ),
        }
    }

    fn get_search_filter(&self) -> SearchFilter {
        let filter = self.get_query_filter();
        if let (true, Some(current)) = (self.skip_dupes, &self.current) {
            SearchFilter {
                not_command_line: Some(current.command_line.clone()),
                ..filter
            }
        } else {
            filter
        }
    }
    /// GNU readline's empty-search guard (`string == 0 || *string == 0`):
    /// an empty needle is not a wildcard and never selects history entries.
    fn is_empty_search(&self) -> bool {
        match &self.query {
            HistoryNavigationQuery::PrefixSearch(needle)
            | HistoryNavigationQuery::SubstringSearch(needle) => needle.is_empty(),
            HistoryNavigationQuery::Normal(_) => false,
        }
    }

    fn navigate_in_direction(
        &mut self,
        history: &dyn History,
        direction: SearchDirection,
    ) -> Result<()> {
        if self.is_empty_search() {
            return Ok(());
        }
        if direction == SearchDirection::Forward && self.current.is_none() {
            // if searching forward but we don't have a starting point, assume we are at the end
            return Ok(());
        }
        let start_id = self.current.as_ref().and_then(|e| e.id);
        let mut next = history.search(SearchQuery {
            start_id,
            end_id: None,
            start_time: None,
            end_time: None,
            direction,
            limit: Some(1),
            filter: self.get_search_filter(),
        })?;
        if next.len() == 1 {
            self.current = Some(next.swap_remove(0));
        } else if direction == SearchDirection::Forward {
            // no result and searching forward: we are at the end
            self.current = None;
        }
        Ok(())
    }

    /// Jump to the oldest entry the current navigation query can reach
    /// (GNU `beginning-of-history`) with one search instead of stepping
    /// back entry by entry. Returns whether the cursor moved: from the
    /// oldest entry, or on a history with nothing matching, it stays put
    /// — the case where GNU's `rl_get_previous_history` dings.
    pub fn jump_to_oldest(&mut self, history: &dyn History) -> Result<bool> {
        if self.is_empty_search() {
            return Ok(false);
        }
        let mut oldest = history.search(SearchQuery {
            start_id: None,
            end_id: None,
            start_time: None,
            end_time: None,
            direction: SearchDirection::Forward,
            limit: Some(1),
            filter: self.get_query_filter(),
        })?;
        let Some(oldest) = oldest.pop() else {
            return Ok(false);
        };
        if self.current.as_ref().map(|e| e.id) == Some(oldest.id) {
            return Ok(false);
        }
        self.current = Some(oldest);
        Ok(true)
    }

    /// Move the cursor past the newest entry, back where the navigation
    /// started (GNU `end-of-history`). Returns whether the cursor was on
    /// an entry — GNU's `rl_maybe_unsave_line` dings when it was not.
    pub fn past_newest(&mut self) -> bool {
        self.current.take().is_some()
    }

    /// Returns the string (if present) at the cursor
    pub fn string_at_cursor(&self) -> Option<String> {
        self.current.as_ref().map(|e| e.command_line.to_string())
    }

    /// Returns the [`HistoryItemId`] of the entry at the cursor, if any
    /// — the engine's `where_history()` analog for
    /// `operate-and-get-next` and `yank-last-arg`.
    pub(crate) fn id_at_cursor(&self) -> Option<super::HistoryItemId> {
        self.current.as_ref().and_then(|e| e.id)
    }

    /// Seed the cursor onto a known entry — used by
    /// `operate-and-get-next`'s preload so navigation continues from
    /// the loaded entry (GNU `set_saved_history` positioning the
    /// history pointer, misc.c).
    pub(crate) fn set_current(&mut self, item: HistoryItem) {
        self.current = Some(item);
    }

    /// The entry the cursor currently stands on, if any — the
    /// engine's isearch fini reads it to reseed a traversal cursor
    /// onto the found entry.
    pub(crate) fn current_item(&self) -> Option<&HistoryItem> {
        self.current.as_ref()
    }

    /// Poll the current [`HistoryNavigationQuery`] mode
    pub fn get_navigation(&self) -> HistoryNavigationQuery {
        self.query.clone()
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use pretty_assertions::assert_eq;

    use crate::LineBuffer;

    use super::super::*;
    use super::*;

    fn create_history() -> (Box<dyn History>, HistoryCursor) {
        let hist = Box::<FileBackedHistory>::default();
        (
            hist,
            HistoryCursor::new(HistoryNavigationQuery::Normal(LineBuffer::default()), None),
        )
    }
    fn create_history_at(cap: usize, path: &Path) -> (Box<dyn History>, HistoryCursor) {
        let hist = Box::new(FileBackedHistory::with_file(cap, path.to_owned()).unwrap());
        (
            hist,
            HistoryCursor::new(HistoryNavigationQuery::Normal(LineBuffer::default()), None),
        )
    }

    fn get_all_entry_texts(hist: &dyn History) -> Vec<String> {
        let res = hist
            .search(SearchQuery::everything(SearchDirection::Forward, None))
            .unwrap();
        let actual: Vec<_> = res.iter().map(|e| e.command_line.to_string()).collect();
        actual
    }
    fn add_text_entries(hist: &mut dyn History, entries: &[impl AsRef<str>]) {
        entries.iter().for_each(|e| {
            hist.save(HistoryItem::from_command_line(e.as_ref()))
                .unwrap();
        });
    }

    #[test]
    fn empty_prefix_search_matches_nothing() -> Result<()> {
        let (mut hist, _) = create_history();
        add_text_entries(hist.as_mut(), &["one", "two"]);
        let mut cursor =
            HistoryCursor::new(HistoryNavigationQuery::PrefixSearch(String::new()), None);

        cursor.back(hist.as_ref())?;
        assert_eq!(cursor.string_at_cursor(), None);
        cursor.forward(hist.as_ref())?;
        assert_eq!(cursor.string_at_cursor(), None);
        assert!(!cursor.jump_to_oldest(hist.as_ref())?);
        assert_eq!(cursor.string_at_cursor(), None);
        Ok(())
    }

    #[test]
    fn empty_substring_search_matches_nothing() -> Result<()> {
        let (mut hist, _) = create_history();
        add_text_entries(hist.as_mut(), &["one", "two"]);
        let mut cursor =
            HistoryCursor::new(HistoryNavigationQuery::SubstringSearch(String::new()), None);

        assert_eq!(cursor.string_at_cursor(), None);
        cursor.back(hist.as_ref())?;
        assert_eq!(cursor.string_at_cursor(), None);
        assert!(!cursor.jump_to_oldest(hist.as_ref())?);
        assert_eq!(cursor.string_at_cursor(), None);
        Ok(())
    }

    #[test]
    fn jump_to_oldest_and_back_to_newest() -> Result<()> {
        let (mut hist, mut cursor) = create_history();
        add_text_entries(hist.as_mut(), &["one", "two", "three"]);

        assert!(cursor.jump_to_oldest(hist.as_ref())?);
        assert_eq!(cursor.string_at_cursor().as_deref(), Some("one"));

        assert!(cursor.past_newest());
        assert_eq!(
            cursor.string_at_cursor(),
            None,
            "past the newest entry is the live line"
        );

        cursor.back(hist.as_ref())?;
        assert_eq!(cursor.string_at_cursor().as_deref(), Some("three"));
        Ok(())
    }

    #[test]
    fn jumps_on_empty_history_are_no_ops() -> Result<()> {
        let (hist, mut cursor) = create_history();
        assert!(!cursor.jump_to_oldest(hist.as_ref())?);
        assert_eq!(cursor.string_at_cursor(), None);
        assert!(!cursor.past_newest());
        assert_eq!(cursor.string_at_cursor(), None);
        Ok(())
    }

    #[test]
    fn to_oldest_jumps_and_then_stays() -> Result<()> {
        let (mut hist, mut cursor) = create_history();
        add_text_entries(hist.as_mut(), &["one", "two", "one"]);

        assert!(cursor.jump_to_oldest(&*hist)?);
        assert_eq!(cursor.string_at_cursor(), Some("one".to_string()));
        assert!(!cursor.jump_to_oldest(&*hist)?);

        cursor.forward(&*hist)?;
        assert_eq!(cursor.string_at_cursor(), Some("two".to_string()));
        Ok(())
    }

    #[test]
    fn to_oldest_honors_the_prefix() -> Result<()> {
        let (mut hist, _) = create_history();
        add_text_entries(hist.as_mut(), &["test", "find me first", "find me"]);

        let mut cursor = HistoryCursor::new(
            HistoryNavigationQuery::PrefixSearch("find".to_string()),
            None,
        );
        assert!(cursor.jump_to_oldest(&*hist)?);
        assert_eq!(cursor.string_at_cursor(), Some("find me first".to_string()));
        Ok(())
    }

    #[test]
    fn to_oldest_without_a_match_stays() -> Result<()> {
        let (mut hist, _) = create_history();
        add_text_entries(hist.as_mut(), &["test"]);

        let mut cursor = HistoryCursor::new(
            HistoryNavigationQuery::PrefixSearch("find".to_string()),
            None,
        );
        assert!(!cursor.jump_to_oldest(&*hist)?);
        assert_eq!(cursor.string_at_cursor(), None);
        Ok(())
    }

    #[test]
    fn past_newest_leaves_the_entries() -> Result<()> {
        let (mut hist, mut cursor) = create_history();
        add_text_entries(hist.as_mut(), &["one", "two"]);

        assert!(!cursor.past_newest());
        cursor.back(&*hist)?;
        assert!(cursor.past_newest());
        assert_eq!(cursor.string_at_cursor(), None);
        Ok(())
    }

    #[test]
    fn accessing_empty_history_returns_nothing() -> Result<()> {
        let (_hist, cursor) = create_history();
        assert_eq!(cursor.string_at_cursor(), None);
        Ok(())
    }

    #[test]
    fn going_forward_in_empty_history_does_not_error_out() -> Result<()> {
        let (hist, mut cursor) = create_history();
        cursor.forward(&*hist)?;
        assert_eq!(cursor.string_at_cursor(), None);
        Ok(())
    }

    #[test]
    fn going_backwards_in_empty_history_does_not_error_out() -> Result<()> {
        let (hist, mut cursor) = create_history();
        cursor.back(&*hist)?;
        assert_eq!(cursor.string_at_cursor(), None);
        Ok(())
    }

    #[test]
    fn going_backwards_bottoms_out() -> Result<()> {
        let (mut hist, mut cursor) = create_history();
        hist.save(HistoryItem::from_command_line("command1"))?;
        hist.save(HistoryItem::from_command_line("command2"))?;
        cursor.back(&*hist)?;
        cursor.back(&*hist)?;
        cursor.back(&*hist)?;
        cursor.back(&*hist)?;
        cursor.back(&*hist)?;
        assert_eq!(cursor.string_at_cursor(), Some("command1".to_string()));
        Ok(())
    }

    #[test]
    fn going_forwards_bottoms_out() -> Result<()> {
        let (mut hist, mut cursor) = create_history();
        hist.save(HistoryItem::from_command_line("command1"))?;
        hist.save(HistoryItem::from_command_line("command2"))?;
        cursor.forward(&*hist)?;
        cursor.forward(&*hist)?;
        cursor.forward(&*hist)?;
        cursor.forward(&*hist)?;
        cursor.forward(&*hist)?;
        assert_eq!(cursor.string_at_cursor(), None);
        Ok(())
    }

    #[test]
    fn appends_keep_consecutive_duplicates() -> Result<()> {
        // Renamed from `appends_only_unique`: the store is faithful
        // (issue #38) — GNU `add_history` (lib/readline/history.c:384)
        // stores what it is given, and duplicate policy is the host's
        // (bash HISTCONTROL), not the store's. Two consecutive saves of
        // the same line are two entries.
        let (mut hist, _) = create_history();
        hist.save(HistoryItem::from_command_line("unique_old"))?;
        hist.save(HistoryItem::from_command_line("test"))?;
        hist.save(HistoryItem::from_command_line("test"))?;
        hist.save(HistoryItem::from_command_line("unique"))?;
        assert_eq!(hist.count_all()?, 4);
        Ok(())
    }

    #[test]
    fn prefix_search_works() -> Result<()> {
        let (mut hist, _) = create_history();
        hist.save(HistoryItem::from_command_line("find me as well"))?;
        hist.save(HistoryItem::from_command_line("test"))?;
        hist.save(HistoryItem::from_command_line("find me"))?;

        let mut cursor = HistoryCursor::new(
            HistoryNavigationQuery::PrefixSearch("find".to_string()),
            None,
        );

        cursor.back(&*hist)?;
        assert_eq!(cursor.string_at_cursor(), Some("find me".to_string()));
        cursor.back(&*hist)?;
        assert_eq!(
            cursor.string_at_cursor(),
            Some("find me as well".to_string())
        );
        Ok(())
    }

    #[test]
    fn prefix_search_bottoms_out() -> Result<()> {
        let (mut hist, _) = create_history();
        hist.save(HistoryItem::from_command_line("find me as well"))?;
        hist.save(HistoryItem::from_command_line("test"))?;
        hist.save(HistoryItem::from_command_line("find me"))?;

        let mut cursor = HistoryCursor::new(
            HistoryNavigationQuery::PrefixSearch("find".to_string()),
            None,
        );
        cursor.back(&*hist)?;
        assert_eq!(cursor.string_at_cursor(), Some("find me".to_string()));
        cursor.back(&*hist)?;
        assert_eq!(
            cursor.string_at_cursor(),
            Some("find me as well".to_string())
        );
        cursor.back(&*hist)?;
        cursor.back(&*hist)?;
        cursor.back(&*hist)?;
        cursor.back(&*hist)?;
        assert_eq!(
            cursor.string_at_cursor(),
            Some("find me as well".to_string())
        );
        Ok(())
    }
    #[test]
    fn prefix_search_returns_to_none() -> Result<()> {
        let (mut hist, _) = create_history();
        hist.save(HistoryItem::from_command_line("find me as well"))?;
        hist.save(HistoryItem::from_command_line("test"))?;
        hist.save(HistoryItem::from_command_line("find me"))?;

        let mut cursor = HistoryCursor::new(
            HistoryNavigationQuery::PrefixSearch("find".to_string()),
            None,
        );
        cursor.back(&*hist)?;
        assert_eq!(cursor.string_at_cursor(), Some("find me".to_string()));
        cursor.back(&*hist)?;
        assert_eq!(
            cursor.string_at_cursor(),
            Some("find me as well".to_string())
        );
        cursor.forward(&*hist)?;
        assert_eq!(cursor.string_at_cursor(), Some("find me".to_string()));
        cursor.forward(&*hist)?;
        assert_eq!(cursor.string_at_cursor(), None);
        cursor.forward(&*hist)?;
        assert_eq!(cursor.string_at_cursor(), None);
        Ok(())
    }

    #[test]
    fn prefix_search_ignores_consecutive_equivalent_entries_going_backwards() -> Result<()> {
        let (mut hist, _) = create_history();
        hist.save(HistoryItem::from_command_line("find me as well"))?;
        hist.save(HistoryItem::from_command_line("find me once"))?;
        hist.save(HistoryItem::from_command_line("test"))?;
        hist.save(HistoryItem::from_command_line("find me once"))?;

        let mut cursor = HistoryCursor::new(
            HistoryNavigationQuery::PrefixSearch("find".to_string()),
            None,
        );
        cursor.back(&*hist)?;
        assert_eq!(cursor.string_at_cursor(), Some("find me once".to_string()));
        cursor.back(&*hist)?;
        assert_eq!(
            cursor.string_at_cursor(),
            Some("find me as well".to_string())
        );
        Ok(())
    }

    #[test]
    fn prefix_search_ignores_consecutive_equivalent_entries_going_forwards() -> Result<()> {
        let (mut hist, _) = create_history();
        hist.save(HistoryItem::from_command_line("find me once"))?;
        hist.save(HistoryItem::from_command_line("test"))?;
        hist.save(HistoryItem::from_command_line("find me once"))?;
        hist.save(HistoryItem::from_command_line("find me as well"))?;

        let mut cursor = HistoryCursor::new(
            HistoryNavigationQuery::PrefixSearch("find".to_string()),
            None,
        );
        cursor.back(&*hist)?;
        assert_eq!(
            cursor.string_at_cursor(),
            Some("find me as well".to_string())
        );
        cursor.back(&*hist)?;
        cursor.back(&*hist)?;
        assert_eq!(cursor.string_at_cursor(), Some("find me once".to_string()));
        cursor.forward(&*hist)?;
        assert_eq!(
            cursor.string_at_cursor(),
            Some("find me as well".to_string())
        );
        cursor.forward(&*hist)?;
        assert_eq!(cursor.string_at_cursor(), None);
        Ok(())
    }

    #[test]
    fn substring_search_works() -> Result<()> {
        let (mut hist, _) = create_history();
        hist.save(HistoryItem::from_command_line("substring"))?;
        hist.save(HistoryItem::from_command_line("don't find me either"))?;
        hist.save(HistoryItem::from_command_line("prefix substring"))?;
        hist.save(HistoryItem::from_command_line("don't find me"))?;
        hist.save(HistoryItem::from_command_line("prefix substring suffix"))?;

        let mut cursor = HistoryCursor::new(
            HistoryNavigationQuery::SubstringSearch("substring".to_string()),
            None,
        );
        cursor.back(&*hist)?;
        assert_eq!(
            cursor.string_at_cursor(),
            Some("prefix substring suffix".to_string())
        );
        cursor.back(&*hist)?;
        assert_eq!(
            cursor.string_at_cursor(),
            Some("prefix substring".to_string())
        );
        cursor.back(&*hist)?;
        assert_eq!(cursor.string_at_cursor(), Some("substring".to_string()));
        Ok(())
    }

    #[test]
    fn empty_commands_are_not_saved_or_navigated() -> Result<()> {
        let (mut hist, mut cursor) = create_history();

        let saved = hist.save(HistoryItem::from_command_line(""))?;
        assert_eq!(saved.id, None);
        assert_eq!(hist.count_all()?, 0);

        cursor.back(&*hist)?;
        assert_eq!(cursor.string_at_cursor(), None);
        Ok(())
    }

    #[test]
    fn unicode_prefix_search_moves_back_and_forward() -> Result<()> {
        let (mut hist, _) = create_history();
        add_text_entries(
            hist.as_mut(),
            &["検索 alpha", "other", "検索 beta", "漢字 🙂"],
        );

        let mut cursor = HistoryCursor::new(
            HistoryNavigationQuery::PrefixSearch("検索".to_string()),
            None,
        );
        cursor.back(&*hist)?;
        assert_eq!(cursor.string_at_cursor(), Some("検索 beta".to_string()));
        cursor.back(&*hist)?;
        assert_eq!(cursor.string_at_cursor(), Some("検索 alpha".to_string()));
        cursor.forward(&*hist)?;
        assert_eq!(cursor.string_at_cursor(), Some("検索 beta".to_string()));
        cursor.forward(&*hist)?;
        assert_eq!(cursor.string_at_cursor(), None);
        Ok(())
    }

    #[test]
    fn unicode_substring_search_matches_wide_and_combining_text() -> Result<()> {
        let (mut hist, _) = create_history();
        add_text_entries(
            hist.as_mut(),
            &["plain", "wide 漢字 text", "combining e\u{301}"],
        );

        let mut wide = HistoryCursor::new(
            HistoryNavigationQuery::SubstringSearch("漢字".to_string()),
            None,
        );
        wide.back(&*hist)?;
        assert_eq!(wide.string_at_cursor(), Some("wide 漢字 text".to_string()));

        let mut combining = HistoryCursor::new(
            HistoryNavigationQuery::SubstringSearch("e\u{301}".to_string()),
            None,
        );
        combining.back(&*hist)?;
        assert_eq!(
            combining.string_at_cursor(),
            Some("combining e\u{301}".to_string())
        );
        Ok(())
    }

    #[test]
    fn get_navigation_preserves_the_normal_query_line_buffer() {
        let mut line_buffer = LineBuffer::default();
        line_buffer.set_buffer("draft é🙂".to_string());
        let query = HistoryNavigationQuery::Normal(line_buffer);
        let cursor = HistoryCursor::new(query.clone(), None);

        assert_eq!(cursor.get_navigation(), query);
    }

    #[test]
    fn persists_unicode_entries() -> Result<()> {
        use tempfile::tempdir;

        let tmp = tempdir().unwrap();
        let histfile = tmp.path().join(".history");
        let entries = vec!["検索 漢字", "wide 🙂🙂", "combining e\u{301}"];

        {
            let (mut writing_hist, _) = create_history_at(5, &histfile);
            add_text_entries(writing_hist.as_mut(), &entries);
        }

        let (reading_hist, _) = create_history_at(5, &histfile);
        assert_eq!(entries, get_all_entry_texts(reading_hist.as_ref()));

        tmp.close().unwrap();
        Ok(())
    }

    #[test]
    fn writes_to_new_file() -> Result<()> {
        use tempfile::tempdir;

        let tmp = tempdir().unwrap();
        // check that it also works for a path where the directory has not been created yet
        let histfile = tmp.path().join("nested_path").join(".history");

        let entries = vec!["test", "text", "more test text"];

        {
            let (mut hist, _) = create_history_at(5, &histfile);

            add_text_entries(hist.as_mut(), &entries);
            // As `hist` goes out of scope and get's dropped, its contents are flushed to disk
        }

        let (reading_hist, _) = create_history_at(5, &histfile);
        let actual = get_all_entry_texts(reading_hist.as_ref());
        assert_eq!(entries, actual);

        tmp.close().unwrap();
        Ok(())
    }

    #[test]
    fn persists_newlines_in_entries() -> Result<()> {
        use tempfile::tempdir;

        let tmp = tempdir().unwrap();
        let histfile = tmp.path().join(".history");

        let entries = vec![
            "test",
            "multiline\nentry\nunix",
            "multiline\r\nentry\r\nwindows",
            "more test text",
        ];

        {
            let (mut writing_hist, _) = create_history_at(5, &histfile);
            add_text_entries(writing_hist.as_mut(), &entries);
            // As `hist` goes out of scope and get's dropped, its contents are flushed to disk
        }

        let (reading_hist, _) = create_history_at(5, &histfile);

        let actual: Vec<_> = get_all_entry_texts(reading_hist.as_ref());
        assert_eq!(entries, actual);

        tmp.close().unwrap();
        Ok(())
    }

    #[test]
    fn truncates_file_to_capacity() -> Result<()> {
        use tempfile::tempdir;

        let tmp = tempdir().unwrap();
        let histfile = tmp.path().join(".history");

        let capacity = 5;
        let initial_entries = vec!["test 1", "test 2"];
        let appending_entries = vec!["test 3", "test 4"];
        let expected_appended_entries = vec!["test 1", "test 2", "test 3", "test 4"];
        let truncating_entries = vec!["test 5", "test 6", "test 7", "test 8"];
        let expected_truncated_entries = vec!["test 4", "test 5", "test 6", "test 7", "test 8"];

        {
            let (mut writing_hist, _) = create_history_at(capacity, &histfile);
            add_text_entries(writing_hist.as_mut(), &initial_entries);
            // As `hist` goes out of scope and get's dropped, its contents are flushed to disk
        }

        {
            let (mut appending_hist, _) = create_history_at(capacity, &histfile);
            add_text_entries(appending_hist.as_mut(), &appending_entries);
            // As `hist` goes out of scope and get's dropped, its contents are flushed to disk
            let actual: Vec<_> = get_all_entry_texts(appending_hist.as_ref());
            assert_eq!(expected_appended_entries, actual);
        }

        {
            let (mut truncating_hist, _) = create_history_at(capacity, &histfile);
            add_text_entries(truncating_hist.as_mut(), &truncating_entries);
            let actual: Vec<_> = get_all_entry_texts(truncating_hist.as_ref());
            assert_eq!(expected_truncated_entries, actual);
            // As `hist` goes out of scope and get's dropped, its contents are flushed to disk
        }

        let (reading_hist, _) = create_history_at(capacity, &histfile);

        let actual: Vec<_> = get_all_entry_texts(reading_hist.as_ref());
        assert_eq!(expected_truncated_entries, actual);

        tmp.close().unwrap();
        Ok(())
    }

    #[test]
    fn truncates_too_large_file() -> Result<()> {
        use tempfile::tempdir;

        let tmp = tempdir().unwrap();
        let histfile = tmp.path().join(".history");

        let overly_large_previous_entries = vec![
            "test 1", "test 2", "test 3", "test 4", "test 5", "test 6", "test 7", "test 8",
        ];
        let expected_truncated_entries = vec!["test 4", "test 5", "test 6", "test 7", "test 8"];

        {
            let (mut writing_hist, _) = create_history_at(10, &histfile);
            add_text_entries(writing_hist.as_mut(), &overly_large_previous_entries);
            // As `hist` goes out of scope and get's dropped, its contents are flushed to disk
        }

        {
            let (truncating_hist, _) = create_history_at(5, &histfile);

            let actual: Vec<_> = get_all_entry_texts(truncating_hist.as_ref());
            assert_eq!(expected_truncated_entries, actual);
            // As `hist` goes out of scope and get's dropped, its contents are flushed to disk
        }

        let (reading_hist, _) = create_history_at(5, &histfile);

        let actual: Vec<_> = get_all_entry_texts(reading_hist.as_ref());
        assert_eq!(expected_truncated_entries, actual);

        tmp.close().unwrap();
        Ok(())
    }

    #[test]
    fn concurrent_histories_do_not_erase_each_other() -> Result<()> {
        use tempfile::tempdir;

        let tmp = tempdir().unwrap();
        let histfile = tmp.path().join(".history");

        let capacity = 7;
        let initial_entries = vec!["test 1", "test 2", "test 3", "test 4", "test 5"];
        let entries_a = vec!["A1", "A2", "A3"];
        let entries_b = vec!["B1", "B2", "B3"];
        let expected_entries = vec!["test 5", "B1", "B2", "B3", "A1", "A2", "A3"];

        {
            let (mut writing_hist, _) = create_history_at(capacity, &histfile);
            add_text_entries(writing_hist.as_mut(), &initial_entries);
            // As `hist` goes out of scope and get's dropped, its contents are flushed to disk
        }

        {
            let (mut hist_a, _) = create_history_at(capacity, &histfile);

            {
                let (mut hist_b, _) = create_history_at(capacity, &histfile);

                add_text_entries(hist_b.as_mut(), &entries_b);
                // As `hist` goes out of scope and get's dropped, its contents are flushed to disk
            }
            add_text_entries(hist_a.as_mut(), &entries_a);
            // As `hist` goes out of scope and get's dropped, its contents are flushed to disk
        }

        let (reading_hist, _) = create_history_at(capacity, &histfile);

        let actual: Vec<_> = get_all_entry_texts(reading_hist.as_ref());
        assert_eq!(expected_entries, actual);

        tmp.close().unwrap();
        Ok(())
    }

    #[test]
    fn concurrent_histories_are_threadsafe() -> Result<()> {
        use tempfile::tempdir;

        let tmp = tempdir().unwrap();
        let histfile = tmp.path().join(".history");

        let num_threads = 16;
        let capacity = 2 * num_threads + 1;

        let initial_entries: Vec<_> = (0..capacity).map(|i| format!("initial {i}")).collect();

        {
            let (mut writing_hist, _) = create_history_at(capacity, &histfile);
            add_text_entries(writing_hist.as_mut(), &initial_entries);
            // As `hist` goes out of scope and get's dropped, its contents are flushed to disk
        }

        let threads = (0..num_threads)
            .map(|i| {
                let cap = capacity;
                let hfile = histfile.clone();
                std::thread::spawn(move || {
                    let (mut hist, _) = create_history_at(cap, &hfile);
                    hist.save(HistoryItem::from_command_line(format!("A{i}")))
                        .unwrap();
                    hist.sync().unwrap();
                    hist.save(HistoryItem::from_command_line(format!("B{i}")))
                        .unwrap();
                })
            })
            .collect::<Vec<_>>();

        for t in threads {
            t.join().unwrap();
        }

        let (reading_hist, _) = create_history_at(capacity, &histfile);

        let actual: Vec<_> = get_all_entry_texts(reading_hist.as_ref());

        assert!(
            actual.contains(&format!("initial {}", capacity - 1)),
            "Overwrote entry from before threading test"
        );

        for i in 0..num_threads {
            assert!(actual.contains(&format!("A{i}")),);
            assert!(actual.contains(&format!("B{i}")),);
        }

        tmp.close().unwrap();
        Ok(())
    }
}
