//! The Markdown documents of a chat log's answers, re-parsed only when what
//! they were parsed at changes; a session's chat and a followed transcript
//! each keep one.

use std::collections::{BTreeSet, HashMap};
use std::sync::Arc;
use std::sync::atomic::AtomicBool;

use protocol::ChatEntry;

use crate::chat::ChatLog;
use crate::links::IssueContext;
use crate::stretchtext;
use crate::viewer_md_view::{MdDoc, prepare_answer};

/// An answer's parsed document, with the text length, live flag, open
/// stretches and Linear issue context it was parsed at: a change to any of
/// them parses it again.
pub(crate) struct AnswerDoc {
    len: usize,
    live: bool,
    open: BTreeSet<String>,
    issues: IssueContext,
    pub(crate) doc: Arc<MdDoc>,
}

/// By answer id, each answer's parsed document and what it was parsed at.
#[derive(Default)]
pub(crate) struct AnswerDocs(HashMap<String, AnswerDoc>);

impl AnswerDocs {
    /// Parses each answer of `log` whose text is new or changed length, whose live flag changed,
    /// whose stretches opened or closed, or whose issue context is not `issues`, and forgets the
    /// answers that left.
    ///
    /// Args:
    ///     log: The chat log whose answers are parsed.
    ///     issues: The Linear context the answers link issue identifiers against.
    pub(crate) fn refresh(&mut self, log: &ChatLog, issues: &IssueContext) {
        let mut parsed = std::mem::take(&mut self.0);
        let cancel = AtomicBool::new(false);
        let none = BTreeSet::new();
        for entry in log.entries() {
            let ChatEntry::Answer { id, text, live } = entry else {
                continue;
            };
            let open = log.open_stretchtext(id).unwrap_or(&none);
            let doc = parsed
                .remove(id)
                .filter(|doc| {
                    doc.len == text.len()
                        && doc.live == *live
                        && doc.open == *open
                        && doc.issues == *issues
                })
                .unwrap_or_else(|| {
                    let composed = stretchtext::compose(text, open, *live);
                    AnswerDoc {
                        len: text.len(),
                        live: *live,
                        open: open.clone(),
                        issues: issues.clone(),
                        doc: Arc::new(prepare_answer(&composed, issues, &cancel)),
                    }
                });
            self.0.insert(id.clone(), doc);
        }
    }

    /// The parsed document of answer `id`, when the log holds that answer.
    #[must_use]
    pub(crate) fn get(&self, id: &str) -> Option<&AnswerDoc> {
        self.0.get(id)
    }
}
