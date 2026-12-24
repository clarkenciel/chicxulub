//! The palette's matcher, off the UI thread.
//!
//! Scoring a corpus is the one thing in the palette that grows with what the
//! person has open, and the keystroke that asks for it is the one thing that
//! must never wait. So the UI does not score. A worker owns the corpus; the UI
//! sends it jobs (a query, or a change to the corpus) and gets results back as
//! messages, in the shape `backend.rs` already uses for the server: a
//! subscription that hands the UI a sender in a `Ready` event, and sends
//! events back through the subscription's own channel.
//!
//! Three things keep it fast and keep it from flickering:
//!
//! - Every query carries a *generation*, which the UI counts up with each
//!   keystroke. A result carries the generation it answers, and the UI drops
//!   any that is not the latest, so a slow answer to "sp" can never land over
//!   the answer to "split".
//! - The worker keeps only the newest query. Everything queued behind a busy
//!   worker is read before it starts again, and a query that has been
//!   overtaken is not scored at all.
//! - The corpus is built once, when it changes, as [`Entry`]s that lowercase
//!   and classify their text at construction. A keystroke only walks them.
//!
//! The worker is an OS thread rather than a task. Scoring is CPU-bound and
//! never awaits, so on the async runtime it would hold a worker thread for as
//! long as a query takes, in the pool that is also running the connection to
//! the server. A thread of its own costs nothing while idle (it sleeps in
//! `recv`), can be handed a whole queue at once to coalesce, and ends by
//! itself when the UI lets go of its sender. The subscription is what ties it
//! to the application: it starts the thread, and forwards its results into
//! the event loop.

use crate::palette::{self, Entry, Field, Recency};
use std::sync::Arc;
use std::sync::mpsc::{Receiver, Sender};

/// What the UI asks of the worker.
#[derive(Debug)]
pub enum Job {
    /// The commands, replacing the ones held.
    Commands(Vec<Entry>),
    /// The sessions, windows and panes, replacing the ones held.
    Targets(Vec<Entry>),
    /// Rank the corpus for this query. `generation` comes back with the
    /// answer.
    Query { generation: u64, text: String, recency: Recency },
    /// The palette closed: stop answering until the next query, so that a
    /// change to the corpus while nobody is looking costs nothing.
    Closed,
}

/// One line of an answer: the entry, and the letters that matched in it.
///
/// The entry is shared with the worker's corpus, not copied, so an answer of
/// the whole corpus (the empty query) is a list of pointers.
#[derive(Debug, Clone)]
pub struct Row {
    pub entry: Arc<Entry>,
    marks: Vec<(Field, usize)>,
}

impl Row {
    /// The char indices of `field` that the query matched, ascending, as
    /// [`palette::Hit::marks`] gives them.
    pub fn marks(&self, field: Field) -> Vec<usize> {
        self.marks.iter().filter(|(of, _)| *of == field).map(|(_, at)| *at).collect()
    }
}

/// The worker's answer to a query.
#[derive(Debug, Clone)]
pub struct Results {
    /// The generation of the query this answers.
    pub generation: u64,
    pub rows: Vec<Row>,
}

/// What the matcher tells the UI.
#[derive(Debug, Clone)]
pub enum Event {
    /// The first event: how to reach the worker.
    Ready { jobs: Sender<Job> },
    Matched(Results),
}

/// The corpus and the query it is being asked, which is all the worker is.
/// Kept apart from the thread that runs it so that it can be driven by hand:
/// the snapshot tests do, to have an answer at a known point.
#[derive(Default)]
pub struct Worker {
    commands: Vec<Arc<Entry>>,
    targets: Vec<Arc<Entry>>,
    /// Commands, then targets: the order an empty query lists them in.
    corpus: Vec<Arc<Entry>>,
    query: Option<(u64, String, Recency)>,
    /// Whether something has changed since the last answer.
    stale: bool,
}

impl Worker {
    /// Takes in one job. Nothing is scored here.
    pub fn apply(&mut self, job: Job) {
        match job {
            Job::Commands(entries) => {
                self.commands = entries.into_iter().map(Arc::new).collect();
                self.rebuild();
            }
            Job::Targets(entries) => {
                self.targets = entries.into_iter().map(Arc::new).collect();
                self.rebuild();
            }
            Job::Query { generation, text, recency } => {
                // Replaces whatever was held: an older query that was never
                // answered never will be.
                self.query = Some((generation, text, recency));
                self.stale = true;
            }
            Job::Closed => {
                self.query = None;
                self.stale = false;
            }
        }
    }

    fn rebuild(&mut self) {
        self.corpus = self.commands.iter().chain(&self.targets).cloned().collect();
        self.stale = true;
    }

    /// The answer to the newest query, if anything has changed since the last
    /// one. A change to the corpus answers the query still held, under the
    /// same generation, which is how a palette that is open fills in as the
    /// sessions behind it are read.
    pub fn answer(&mut self) -> Option<Results> {
        if !std::mem::take(&mut self.stale) {
            return None;
        }
        let (generation, text, recency) = self.query.as_ref()?;
        let rows = palette::rank(&self.corpus, text, recency)
            .into_iter()
            .map(|hit| Row { entry: Arc::clone(&self.corpus[hit.index]), marks: hit.all_marks().to_vec() })
            .collect();
        Some(Results { generation: *generation, rows })
    }
}

/// Starts the worker. Returns how to give it jobs, and where its answers
/// come out. The thread ends when the last `Sender` is dropped.
pub fn spawn() -> std::io::Result<(Sender<Job>, tokio::sync::mpsc::UnboundedReceiver<Results>)> {
    let (jobs, queue) = std::sync::mpsc::channel();
    let (answers, results) = tokio::sync::mpsc::unbounded_channel();
    std::thread::Builder::new()
        .name("palette-matcher".to_owned())
        .spawn(move || work(queue, answers))?;
    Ok((jobs, results))
}

fn work(queue: Receiver<Job>, answers: tokio::sync::mpsc::UnboundedSender<Results>) {
    let mut worker = Worker::default();
    // Sleeps here until there is something to do.
    while let Ok(job) = queue.recv() {
        worker.apply(job);
        // Whatever else arrived while the last answer was being made. Only
        // the newest query of them is scored.
        while let Ok(job) = queue.try_recv() {
            worker.apply(job);
        }
        if let Some(results) = worker.answer()
            && answers.send(results).is_err()
        {
            // Nothing is listening any more.
            return;
        }
    }
}

/// The matcher as the event loop sees it: starts the worker, hands the UI its
/// sender, then passes its results on.
pub fn stream() -> impl iced::futures::Stream<Item = Event> {
    iced::stream::channel(16, run)
}

async fn run(mut output: iced::futures::channel::mpsc::Sender<Event>) {
    use iced::futures::SinkExt;
    let (jobs, mut results) = match spawn() {
        Ok(spawned) => spawned,
        Err(error) => {
            eprintln!("chicxulub: could not start the palette's matcher: {error}");
            return;
        }
    };
    if output.send(Event::Ready { jobs }).await.is_err() {
        return;
    }
    while let Some(found) = results.recv().await {
        if output.send(Event::Matched(found)).await.is_err() {
            return;
        }
    }
}

/// The UI's end of the matcher: who to send jobs to, which question is the
/// latest, and the last answer that was still current when it came.
#[derive(Default)]
pub struct Matcher {
    jobs: Option<Sender<Job>>,
    generation: u64,
    shown: Option<Results>,
    /// Whether the worker is being asked questions, and so is answering.
    open: bool,
}

impl Matcher {
    pub fn is_open(&self) -> bool {
        self.open
    }

    /// How many questions have been asked: the generation of the latest.
    pub fn generation(&self) -> u64 {
        self.generation
    }

    /// The worker is up. Anything it was told before is gone with the worker
    /// that was told it, so the caller sends its corpus again.
    pub fn ready(&mut self, jobs: Sender<Job>) {
        self.jobs = Some(jobs);
    }

    pub fn is_ready(&self) -> bool {
        self.jobs.is_some()
    }

    fn send(&self, job: Job) {
        if let Some(jobs) = &self.jobs {
            // A worker that has gone cannot be told anything; the next
            // `Ready` replaces it.
            let _ = jobs.send(job);
        }
    }

    pub fn commands(&self, entries: Vec<Entry>) {
        self.send(Job::Commands(entries));
    }

    pub fn targets(&self, entries: Vec<Entry>) {
        self.send(Job::Targets(entries));
    }

    /// The palette opened: nothing is shown until its first answer, so that
    /// a list from the last time it was open is never drawn.
    pub fn open(&mut self, recency: Recency) {
        self.open = true;
        self.shown = None;
        self.ask(String::new(), recency);
    }

    /// A new question. What is shown stays until its answer lands, rather
    /// than blanking between keystrokes.
    pub fn ask(&mut self, text: String, recency: Recency) {
        self.generation += 1;
        self.send(Job::Query { generation: self.generation, text, recency });
    }

    pub fn close(&mut self) {
        self.open = false;
        self.shown = None;
        self.send(Job::Closed);
    }

    /// Keeps an answer if it is to the latest question. An older one is
    /// dropped: it is for a list the person has typed past.
    pub fn accept(&mut self, results: Results) -> bool {
        if results.generation != self.generation {
            return false;
        }
        self.shown = Some(results);
        true
    }

    /// What the palette shows now.
    pub fn rows(&self) -> &[Row] {
        self.shown.as_ref().map_or(&[], |shown| &shown.rows)
    }

    /// Whether what is shown answers the latest question, as opposed to the
    /// one before it, which stays up until the new answer arrives.
    pub fn is_current(&self) -> bool {
        self.shown.as_ref().is_some_and(|shown| shown.generation == self.generation)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    fn pane(block: &str, title: &str) -> Entry {
        Entry::pane("s", "w", block, title, "/home/dan", "zsh")
    }

    fn ask(generation: u64, text: &str) -> Job {
        Job::Query { generation, text: text.to_owned(), recency: Recency::new() }
    }

    fn titles(results: &Results) -> Vec<String> {
        results.rows.iter().map(|row| row.entry.title.clone()).collect()
    }

    #[test]
    fn an_answer_names_the_generation_it_answers_and_marks_what_matched() {
        let mut worker = Worker::default();
        worker.apply(Job::Targets(vec![pane("a", "build"), pane("b", "editor")]));
        worker.apply(ask(7, "bui"));
        let results = worker.answer().expect("a query was asked");
        assert_eq!(results.generation, 7);
        assert_eq!(titles(&results), vec!["build"]);
        assert_eq!(results.rows[0].marks(Field::Title), vec![0, 1, 2]);
    }

    #[test]
    fn nothing_is_answered_until_something_changes_or_is_asked() {
        let mut worker = Worker::default();
        assert!(worker.answer().is_none(), "no query yet");
        worker.apply(ask(1, ""));
        assert!(worker.answer().is_some());
        assert!(worker.answer().is_none(), "the same question is not answered twice");
    }

    #[test]
    fn only_the_newest_of_several_queued_queries_is_answered() {
        let mut worker = Worker::default();
        worker.apply(Job::Targets(vec![pane("a", "build")]));
        for (generation, text) in [(1, "b"), (2, "bu"), (3, "bui")] {
            worker.apply(ask(generation, text));
        }
        assert_eq!(worker.answer().unwrap().generation, 3);
        assert!(worker.answer().is_none());
    }

    #[test]
    fn a_change_to_the_corpus_answers_the_open_query_again_under_its_generation() {
        let mut worker = Worker::default();
        worker.apply(ask(4, "build"));
        assert!(worker.answer().unwrap().rows.is_empty());
        worker.apply(Job::Targets(vec![pane("a", "build")]));
        let again = worker.answer().expect("the corpus changed under an open palette");
        assert_eq!(again.generation, 4);
        assert_eq!(titles(&again), vec!["build"]);
    }

    #[test]
    fn a_closed_palette_is_not_answered_for() {
        let mut worker = Worker::default();
        worker.apply(ask(1, ""));
        let _ = worker.answer();
        worker.apply(Job::Closed);
        worker.apply(Job::Targets(vec![pane("a", "build")]));
        assert!(worker.answer().is_none(), "nobody is looking, so nothing is scored");
    }

    #[test]
    fn the_empty_query_lists_commands_then_targets_with_recents_first() {
        let mut worker = Worker::default();
        worker.apply(Job::Targets(vec![pane("a", "one"), pane("b", "two")]));
        worker.apply(Job::Commands(palette::entries(&Default::default(), None)));
        let recency: Recency = [(palette::pane_id("b"), 0)].into();
        worker.apply(Job::Query { generation: 1, text: String::new(), recency });
        let rows = worker.answer().unwrap().rows;
        assert_eq!(rows[0].entry.id, palette::pane_id("b"));
        let last = rows.last().unwrap();
        assert_eq!(last.entry.id, palette::pane_id("a"), "targets follow commands");
    }

    #[test]
    fn the_matcher_holds_only_the_latest_answer_and_says_when_it_is_current() {
        let mut ui = Matcher::default();
        ui.ask("s".to_owned(), Recency::new());
        ui.ask("sp".to_owned(), Recency::new());
        let answer = |generation| Results { generation, rows: Vec::new() };
        assert!(!ui.accept(answer(1)), "an answer to a question since overtaken is dropped");
        assert!(!ui.is_current());
        assert!(ui.accept(answer(2)));
        assert!(ui.is_current());
        // Typing on keeps the list up, but it is no longer the answer.
        ui.ask("spl".to_owned(), Recency::new());
        assert!(!ui.is_current());
        assert!(ui.accept(answer(3)));
        // A reopened palette starts from nothing, not the last list.
        ui.close();
        assert!(ui.rows().is_empty());
    }

    #[test]
    fn the_thread_answers_over_its_channel_and_ends_with_its_sender() {
        let (jobs, mut results) = spawn().expect("a thread");
        jobs.send(Job::Targets(vec![pane("a", "build"), pane("b", "editor")])).unwrap();
        jobs.send(ask(3, "edit")).unwrap();
        // The worker may answer the corpus change and the query separately;
        // the last answer is what counts.
        let runtime = tokio::runtime::Builder::new_current_thread().enable_time().build().unwrap();
        let last = runtime.block_on(async {
            let mut last = None;
            while let Ok(Some(found)) =
                tokio::time::timeout(Duration::from_millis(500), results.recv()).await
            {
                last = Some(found);
                if last.as_ref().is_some_and(|found| found.generation == 3 && !found.rows.is_empty()) {
                    break;
                }
            }
            last
        });
        let last = last.expect("an answer");
        assert_eq!((last.generation, titles(&last)), (3, vec!["editor".to_owned()]));
        drop(jobs);
        let ended = runtime
            .block_on(async { tokio::time::timeout(Duration::from_millis(500), results.recv()).await });
        assert!(matches!(ended, Ok(None)), "the worker should end when its sender is dropped");
    }
}
