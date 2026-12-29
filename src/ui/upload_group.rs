// SPDX-License-Identifier: GPL-3.0-or-later

//! The uploads of an import to the Immich server (D55;
//! docs/makiety/README.md, 08): how far they got, why they wait, the files
//! in the trash of the server and those that were not uploaded. It is on
//! the summary of an import and on its details in the Log.

use std::cell::{Cell, RefCell};

use adw::prelude::*;
use adw::subclass::prelude::*;
use gettextrs::{gettext, ngettext};
use gtk::glib;

use super::immich_text::{detail, error_texts, keyring_texts};
use crate::db::{FailedUpload, ImportUploads, file_name};
use crate::immich::ImmichError;
use crate::immich::keyring::KeyringError;
use crate::immich::queue;
use crate::pattern::AlbumName;
use crate::ui::count;
use crate::ui::smooth_bar::SmoothBar;
use crate::ui::{folder_away_text, system_said};

/// Why the uploads wait.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Wait {
    /// For the end of an import.
    Import,
    /// For the end of a rename (D110).
    Rename,
    /// The system saves power.
    Power,
    /// The network is metered.
    Metered,
}

/// What the uploads do now.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) enum Status {
    #[default]
    Idle,
    /// A pass is under way, at this many bytes a second once known.
    Running {
        speed: Option<u64>,
    },
    Waiting(Wait),
    /// The server or the network cannot now.
    Later(ImmichError),
    /// Something has to be changed first.
    Blocked(ImmichError),
    /// There is no key, or the keyring did not give it.
    NoKey,
    Keyring(KeyringError),
}

/// What the group shows of an import.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct UploadFacts {
    pub(crate) import: i64,
    pub(crate) uploads: ImportUploads,
    pub(crate) status: Status,
    /// A pass is under way and has none of its files.
    pub(crate) outside_pass: bool,
    /// The folder of the import while it is away, as on a disk unplugged:
    /// the files wait for it (D91).
    pub(crate) away: Option<String>,
    /// Why files on the server are not in their albums, and pairs there not
    /// stacked.
    pub(crate) album: Option<ImmichError>,
    pub(crate) stacks: Option<ImmichError>,
    /// The server of the settings.
    pub(crate) server: Option<String>,
    /// On its details in the Log, where an import made before there was a
    /// server can be uploaded.
    pub(crate) in_log: bool,
    /// “Delete only after the upload” is on.
    pub(crate) after_upload: bool,
}

/// A button of the row of the state.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Button {
    UploadNow,
    TryAgain,
    Preferences,
    None,
}

/// What the rows say.
#[derive(Clone, Debug, PartialEq)]
enum State {
    /// Nothing of the import is uploaded or is to be.
    Nothing,
    /// So many files can be.
    Offer(u64),
    Uploading {
        title: String,
        subtitle: String,
        fraction: f64,
    },
    Told {
        title: String,
        subtitle: String,
        /// The cause, for the tooltip.
        detail: Option<String>,
        button: Button,
    },
}

mod imp {
    use super::*;

    #[derive(Default, gtk::CompositeTemplate)]
    #[template(resource = "/me/bojanowski/Harvest/ui/upload-group.ui")]
    pub(crate) struct UploadGroup {
        #[template_child]
        pub(crate) progress_row: TemplateChild<adw::PreferencesRow>,
        pub(crate) smooth: SmoothBar,
        #[template_child]
        pub(crate) progress_title: TemplateChild<gtk::Label>,
        #[template_child]
        pub(crate) progress_subtitle: TemplateChild<gtk::Label>,
        #[template_child]
        pub(crate) progress_bar: TemplateChild<gtk::ProgressBar>,
        #[template_child]
        pub(crate) state_row: TemplateChild<adw::ActionRow>,
        #[template_child]
        pub(crate) upload_button: TemplateChild<gtk::Button>,
        #[template_child]
        pub(crate) preferences_button: TemplateChild<gtk::Button>,
        #[template_child]
        pub(crate) trash_row: TemplateChild<adw::ActionRow>,
        #[template_child]
        pub(crate) no_album_row: TemplateChild<adw::ActionRow>,
        #[template_child]
        pub(crate) album_row: TemplateChild<adw::ActionRow>,
        #[template_child]
        pub(crate) album_button: TemplateChild<gtk::Button>,
        #[template_child]
        pub(crate) stack_row: TemplateChild<adw::ActionRow>,
        #[template_child]
        pub(crate) stack_button: TemplateChild<gtk::Button>,
        #[template_child]
        pub(crate) upload_all_row: TemplateChild<adw::ButtonRow>,
        #[template_child]
        pub(crate) failed_group: TemplateChild<adw::PreferencesGroup>,
        #[template_child]
        pub(crate) failed_list: TemplateChild<gtk::ListBox>,
        /// What the list has.
        pub(crate) failed: RefCell<Vec<FailedUpload>>,
        /// The quarter of the import a screen reader heard last.
        pub(crate) told: Cell<u32>,
        pub(crate) import: Cell<i64>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for UploadGroup {
        const NAME: &'static str = "HarvestUploadGroup";
        type Type = super::UploadGroup;
        type ParentType = adw::Bin;

        fn class_init(klass: &mut Self::Class) {
            klass.bind_template();
        }

        fn instance_init(obj: &glib::subclass::InitializingObject<Self>) {
            obj.init_template();
        }
    }

    impl ObjectImpl for UploadGroup {
        fn constructed(&self) {
            self.parent_constructed();
            // The bar is named by the title over it.
            self.progress_bar
                .update_relation(&[gtk::accessible::Relation::LabelledBy(&[self
                    .progress_title
                    .upcast_ref()])]);
        }
    }
    impl WidgetImpl for UploadGroup {}
    impl BinImpl for UploadGroup {}
}

glib::wrapper! {
    pub(crate) struct UploadGroup(ObjectSubclass<imp::UploadGroup>)
        @extends adw::Bin, gtk::Widget,
        @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget;
}

impl UploadGroup {
    /// Shows the uploads of an import; hidden when there is nothing to
    /// tell.
    pub(crate) fn show(&self, facts: &UploadFacts) {
        let imp = self.imp();
        if imp.import.replace(facts.import) != facts.import {
            imp.told.set(0);
        }
        let state = state_of(facts);
        self.set_visible(state != State::Nothing);
        self.show_state(&state, facts.import);
        let trashed = facts.uploads.trashed;
        imp.trash_row.set_visible(trashed > 0);
        imp.trash_row.set_title(&trash_text(trashed));
        for (row, button, texts, error) in [
            (
                &imp.album_row,
                &imp.album_button,
                album_texts(facts),
                &facts.album,
            ),
            (
                &imp.stack_row,
                &imp.stack_button,
                stack_texts(facts),
                &facts.stacks,
            ),
        ] {
            row.set_visible(texts.is_some());
            if let Some((title, subtitle)) = texts {
                row.set_title(&title);
                row.set_subtitle(&subtitle);
                row.set_tooltip_text(error.as_ref().map(detail).as_deref());
                button.set_action_target_value(Some(&facts.import.to_variant()));
                button.set_action_name(Some("win.upload-now"));
            }
        }
        let no_album = files_without_album(&facts.uploads);
        imp.no_album_row.set_visible(no_album > 0);
        imp.no_album_row.set_title(&no_album_text(no_album));
        self.show_failed(&facts.uploads.failed);
    }

    fn show_state(&self, state: &State, import: i64) {
        let imp = self.imp();
        // An upload that starts shows where it is at once.
        let went_on = imp.progress_row.is_visible();
        imp.progress_row
            .set_visible(matches!(state, State::Uploading { .. }));
        imp.state_row
            .set_visible(matches!(state, State::Told { .. }));
        imp.upload_all_row
            .set_visible(matches!(state, State::Offer(_)));
        let target = import.to_variant();
        match state {
            State::Nothing => {}
            State::Offer(files) => {
                let row = &imp.upload_all_row;
                row.set_title(&offer_text(*files));
                row.set_action_target_value(Some(&target));
                row.set_action_name(Some("win.upload-now"));
            }
            State::Uploading {
                title,
                subtitle,
                fraction,
            } => {
                imp.progress_title.set_label(title);
                imp.progress_subtitle.set_label(subtitle);
                imp.progress_subtitle.set_visible(!subtitle.is_empty());
                if went_on {
                    imp.smooth.set(&imp.progress_bar, *fraction);
                } else {
                    imp.smooth.set_now(&imp.progress_bar, *fraction);
                }
                // A screen reader hears it at each quarter.
                let quarter = ((fraction * 4.0).floor() as u32).min(3);
                if quarter > imp.told.replace(quarter) {
                    self.announce(title, gtk::AccessibleAnnouncementPriority::Low);
                }
            }
            State::Told {
                title,
                subtitle,
                detail,
                button,
            } => {
                imp.state_row.set_title(title);
                imp.state_row.set_subtitle(subtitle);
                imp.state_row.set_tooltip_text(detail.as_deref());
                let upload = &imp.upload_button;
                upload.set_visible(matches!(button, Button::UploadNow | Button::TryAgain));
                upload.set_label(&if *button == Button::TryAgain {
                    gettext("T_ry Again")
                } else {
                    gettext("_Upload Now")
                });
                upload.set_action_target_value(Some(&target));
                upload.set_action_name(Some("win.upload-now"));
                imp.preferences_button
                    .set_visible(*button == Button::Preferences);
            }
        }
    }

    fn show_failed(&self, failed: &[FailedUpload]) {
        let imp = self.imp();
        imp.failed_group.set_visible(!failed.is_empty());
        if *imp.failed.borrow() == failed {
            return;
        }
        imp.failed_list.remove_all();
        for upload in failed {
            let (text, detail) = failed_texts(&upload.error);
            let row = super::marked_row(
                file_name(&upload.target_path),
                &text,
                Some(detail.as_deref().unwrap_or(&upload.target_path)),
                "dialog-warning-symbolic",
                "warning",
            );
            imp.failed_list.append(&row);
        }
        imp.failed.replace(failed.to_vec());
    }
}

/// The files went to another server than that of the settings, or through
/// another address of it, and the gate wants them on this one (D90).
fn elsewhere(facts: &UploadFacts) -> bool {
    facts.after_upload && facts.server.is_some() && facts.uploads.server != facts.server
}

/// What the rows say of `facts`.
fn state_of(facts: &UploadFacts) -> State {
    let uploads = &facts.uploads;
    if uploads.total == 0 {
        return match (facts.in_log && facts.server.is_some(), uploads.others) {
            (true, others) if others > 0 => State::Offer(others),
            _ => State::Nothing,
        };
    }
    let there = uploads.already.saturating_sub(uploads.trashed);
    if uploads.waiting == 0 {
        let sent = uploads.done.saturating_sub(uploads.already);
        let (title, subtitle) = if sent > 0 || uploads.done == 0 {
            (sent_text(sent), there_text(there).unwrap_or_default())
        } else {
            (there_text(there).unwrap_or_default(), String::new())
        };
        return State::Told {
            // Only files in the trash: their row says so.
            title: if title.is_empty() {
                sent_text(0)
            } else {
                title
            },
            subtitle,
            detail: None,
            button: if !uploads.failed.is_empty() {
                Button::TryAgain
            } else if uploads.trashed > 0 || elsewhere(facts) {
                Button::UploadNow
            } else {
                Button::None
            },
        };
    }
    // A pass takes the files that wait for the server of the settings.
    let for_this_server = facts.server.is_some() && uploads.server == facts.server;
    if let Status::Running { speed } = facts.status
        && for_this_server
        && !facts.outside_pass
    {
        let mut parts: Vec<String> = there_text(there).into_iter().collect();
        if let Some(speed) = speed {
            parts.push(format!("{}/s", glib::format_size(speed)));
        }
        return State::Uploading {
            title: gettext("Uploading {done} of {n}")
                .replace("{done}", &uploads.done.to_string())
                .replace("{n}", &uploads.total.to_string()),
            subtitle: parts.join(" · "),
            fraction: if uploads.bytes > 0 {
                (uploads.bytes_done as f64 / uploads.bytes as f64).clamp(0.0, 1.0)
            } else {
                0.0
            },
        };
    }
    let (subtitle, detail, button) = waiting_texts(facts);
    State::Told {
        title: waiting_text(uploads.waiting),
        subtitle,
        detail,
        button,
    }
}

/// Why files wait, the cause for a tooltip, and what can be done.
fn waiting_texts(facts: &UploadFacts) -> (String, Option<String>, Button) {
    if facts.server.is_none() {
        let text = gettext("No Immich server is set");
        return (text, None, Button::Preferences);
    }
    if facts.uploads.server != facts.server {
        // Translators: the files of an import wait for a server that is not
        // the one of the preferences any more.
        let text = gettext("They wait for {server}")
            .replace("{server}", facts.uploads.server.as_deref().unwrap_or(""));
        return (text, None, Button::UploadNow);
    }
    if let Some(folder) = &facts.away {
        return (folder_away_text(folder), None, Button::UploadNow);
    }
    let status = &facts.status;
    let mut text = status_text(status).unwrap_or_default();
    if text.is_empty() && facts.uploads.tried > 0 {
        text = stumbled_text(facts.uploads.tried);
    }
    let (detail, button) = match status {
        Status::Idle => (None, Button::UploadNow),
        // The pass under way has none of them.
        Status::Running { .. } => {
            // Translators: the files of an import are uploaded after those
            // that go now.
            text = gettext("Waiting in queue");
            (None, Button::None)
        }
        Status::Waiting(_) => (None, Button::None),
        Status::Later(error) => (Some(detail(error)), Button::UploadNow),
        Status::Blocked(error) => {
            let button = match error {
                ImmichError::TooOld(_) => Button::None,
                ImmichError::NoSpace | ImmichError::Refused { .. } => Button::UploadNow,
                _ => Button::Preferences,
            };
            (Some(detail(error)), button)
        }
        Status::NoKey => (None, Button::Preferences),
        Status::Keyring(error) => (keyring_texts(error).1, Button::UploadNow),
    };
    (text, detail, button)
}

/// Why the files wait, when the uploads are not under way and something
/// stands in their way.
pub(super) fn status_text(status: &Status) -> Option<String> {
    match status {
        Status::Idle | Status::Running { .. } => None,
        Status::Waiting(wait) => Some(wait_text(*wait)),
        Status::Later(_) => Some(gettext(
            "The Immich server does not answer. The upload goes on when it does.",
        )),
        Status::Blocked(error) => Some(joined(error_texts(error))),
        Status::NoKey => Some(gettext("There is no API key for the Immich server")),
        Status::Keyring(error) => Some(keyring_texts(error).0),
    }
}

/// The text of a notification: of an error that stays until something is
/// changed, unless the window is looked at or it was told (D55).
pub(super) fn notification(status: &Status, active: bool, told: Option<&Status>) -> Option<String> {
    let stays = matches!(
        status,
        Status::Blocked(_) | Status::NoKey | Status::Keyring(_)
    );
    (stays && !active && told != Some(status))
        .then(|| status_text(status))
        .flatten()
}

/// The line over the Log: how far a pass got, or why files wait.
pub(super) fn line_text(status: &Status, (done, files): (usize, usize)) -> Option<String> {
    if !matches!(status, Status::Running { .. }) {
        return status_text(status);
    }
    // A pass has not asked yet.
    (files > 0).then(|| {
        // Translators: over the Log while files are uploaded.
        gettext("Uploading to Immich: {done} of {n}")
            .replace("{done}", &done.to_string())
            .replace("{n}", &files.to_string())
    })
}

/// What the row of the files that are not in their album says, and why.
fn album_texts(facts: &UploadFacts) -> Option<(String, String)> {
    let files = facts.uploads.to_album;
    let title = ngettext(
        "{n} file is not in its album",
        "{n} files are not in their album",
        count(files),
    );
    left_texts(facts, files, &title, facts.album.as_ref())
}

/// What the row of the RAW+JPG pairs that are not stacked says, and why
/// (D109).
fn stack_texts(facts: &UploadFacts) -> Option<(String, String)> {
    let pairs = facts.uploads.to_stack;
    let title = ngettext(
        // Translators: pairs uploaded to Immich that are not one stack each.
        "{n} RAW+JPG pair is not stacked",
        "{n} RAW+JPG pairs are not stacked",
        count(pairs),
    );
    left_texts(facts, pairs, &title, facts.stacks.as_ref())
}

/// `title` with the number `left` of what was not sorted on the server, if
/// any, and the reason: once the rest is done.
fn left_texts(
    facts: &UploadFacts,
    left: u64,
    title: &str,
    error: Option<&ImmichError>,
) -> Option<(String, String)> {
    let running = matches!(facts.status, Status::Running { .. });
    if left == 0 || facts.uploads.waiting > 0 || running {
        return None;
    }
    let why = error.map(error_texts).map(joined);
    let why = why.or_else(|| status_text(&facts.status));
    Some((
        title.replace("{n}", &left.to_string()),
        why.unwrap_or_default(),
    ))
}

/// An error and what to do about it, in one text.
fn joined((title, more): (String, String)) -> String {
    if more.is_empty() {
        title
    } else {
        format!("{title}. {more}")
    }
}

/// Why the uploads wait.
pub(super) fn wait_text(wait: Wait) -> String {
    match wait {
        Wait::Import => gettext("The upload waits for the end of the import"),
        Wait::Rename => gettext("Upload is waiting for the current rename to finish"),
        Wait::Power => gettext("The upload waits while the system saves power"),
        Wait::Metered => gettext("The upload waits for a network that is not metered"),
    }
}

/// “140 files wait for the upload”.
pub(super) fn waiting_text(files: u64) -> String {
    ngettext(
        "{n} file waits for the upload",
        "{n} files wait for the upload",
        count(files),
    )
    .replace("{n}", &files.to_string())
}

/// Files the server failed on, which are tried again.
fn stumbled_text(files: u64) -> String {
    ngettext(
        "The server failed on {n} file",
        "The server failed on {n} files",
        count(files),
    )
    .replace("{n}", &files.to_string())
}

fn sent_text(files: u64) -> String {
    ngettext("{n} file uploaded", "{n} files uploaded", count(files))
        .replace("{n}", &files.to_string())
}

/// “12 were on the server already”, when some were.
fn there_text(files: u64) -> Option<String> {
    (files > 0).then(|| {
        // Translators: of the files to upload.
        ngettext(
            "{n} was on the server already",
            "{n} were on the server already",
            count(files),
        )
        .replace("{n}", &files.to_string())
    })
}

fn trash_text(files: u64) -> String {
    ngettext(
        "{n} file is in the trash of Immich",
        "{n} files are in the trash of Immich",
        count(files),
    )
    .replace("{n}", &files.to_string())
}

/// The files of `uploads` whose album has no name: it is that of their
/// session alone, and the session has none.
fn files_without_album(uploads: &ImportUploads) -> u64 {
    let album = uploads.album.as_deref();
    let album = album.and_then(|name| AlbumName::parse(name).ok().flatten());
    if album.is_some_and(|album| album.needs_session()) {
        uploads.no_session
    } else {
        0
    }
}

fn no_album_text(files: u64) -> String {
    ngettext(
        // Translators: files uploaded to Immich whose album is named after
        // their session, and the session has no name.
        "{n} file will not be added to an album because the album name is empty",
        "{n} files will not be added to an album because the album name is empty",
        count(files),
    )
    .replace("{n}", &files.to_string())
}

fn offer_text(files: u64) -> String {
    ngettext(
        "Upload {n} File to Immich",
        "Upload {n} Files to Immich",
        count(files),
    )
    .replace("{n}", &files.to_string())
}

/// Why a file was not uploaded, and what the server said, for a tooltip.
fn failed_texts(error: &str) -> (String, Option<String>) {
    let text = match error {
        queue::MISSING => gettext("The copy is not in its place"),
        queue::CHANGED => gettext("The copy changed since the import"),
        queue::UNREADABLE => gettext("The copy could not be read"),
        queue::SIDECAR => gettext("The XMP file of the photo could not be read"),
        queue::UNSUPPORTED => gettext("Immich does not support this format"),
        queue::TOO_LARGE => gettext("The file is too large for the server"),
        queue::GONE => gettext("It is no longer on the server"),
        queue::IN_TRASH => trash_text(1),
        other => {
            let said = other.strip_prefix(queue::REFUSED).unwrap_or(other);
            return (gettext("Immich refused the file"), Some(system_said(&said)));
        }
    };
    (text, None)
}

#[cfg(test)]
mod tests {
    use super::*;

    const SERVER: &str = "https://photos.example.org";

    fn facts(total: u64, done: u64, already: u64) -> UploadFacts {
        UploadFacts {
            import: 1,
            uploads: ImportUploads {
                server: Some(SERVER.to_owned()),
                destination: "/mnt/photos".to_owned(),
                total,
                done,
                already,
                trashed: 0,
                waiting: total - done,
                tried: 0,
                to_album: 0,
                album: None,
                no_session: 0,
                to_stack: 0,
                others: 0,
                bytes: total * 100,
                bytes_done: done * 100,
                failed: Vec::new(),
            },
            status: Status::Idle,
            outside_pass: false,
            away: None,
            album: None,
            stacks: None,
            server: Some(SERVER.to_owned()),
            in_log: false,
            after_upload: false,
        }
    }

    /// A file found in the trash of the server may have been restored
    /// there: “Upload Now” asks about it again (D90).
    #[test]
    fn a_file_in_the_trash_can_be_asked_about_again() {
        let mut in_trash = facts(3, 3, 1);
        in_trash.uploads.trashed = 1;
        assert_eq!(told(&in_trash).2, Button::UploadNow);
        assert_eq!(told(&facts(3, 3, 1)).2, Button::None);
    }

    /// Files uploaded through another address than that of the settings,
    /// such as another one of the same server: with deletion only after the
    /// upload, “Upload Now” asks the server of the settings about them
    /// (D90).
    #[test]
    fn files_uploaded_elsewhere_can_go_to_this_server_before_a_deletion() {
        let mut elsewhere = facts(3, 3, 0);
        elsewhere.uploads.server = Some("http://192.168.1.10:2283".to_owned());
        assert_eq!(told(&elsewhere).2, Button::None);
        elsewhere.after_upload = true;
        assert_eq!(told(&elsewhere).2, Button::UploadNow);
        elsewhere.server = None;
        assert_eq!(told(&elsewhere).2, Button::None);
    }

    fn told(facts: &UploadFacts) -> (String, String, Button) {
        match state_of(facts) {
            State::Told {
                title,
                subtitle,
                button,
                ..
            } => (title, subtitle, button),
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn an_upload_under_way_tells_how_far_it_got() {
        let mut facts = facts(140, 128, 12);
        facts.status = Status::Running {
            speed: Some(11_000_000),
        };
        let state = state_of(&facts);
        assert_eq!(
            state,
            State::Uploading {
                title: "Uploading 128 of 140".to_owned(),
                subtitle: "12 were on the server already · 11.0\u{a0}MB/s".to_owned(),
                fraction: 128.0 / 140.0,
            }
        );
        facts.status = Status::Running { speed: None };
        facts.uploads.already = 0;
        let State::Uploading { subtitle, .. } = state_of(&facts) else {
            panic!("not uploading");
        };
        assert_eq!(subtitle, "");
    }

    #[test]
    fn an_upload_that_is_over_tells_what_went_and_what_was_there() {
        let is = |facts: &UploadFacts, title: &str, subtitle: &str| {
            // Those in the trash can be asked about again.
            let button = if facts.uploads.trashed > 0 {
                Button::UploadNow
            } else {
                Button::None
            };
            let expected = (title.to_owned(), subtitle.to_owned(), button);
            assert_eq!(told(facts), expected);
        };
        let all = facts(140, 140, 12);
        is(&all, "128 files uploaded", "12 were on the server already");
        is(&facts(5, 5, 0), "5 files uploaded", "");
        is(&facts(5, 5, 5), "5 were on the server already", "");
        // Those in the trash have a row of their own.
        let mut trashed = facts(5, 5, 3);
        trashed.uploads.trashed = 2;
        is(&trashed, "2 files uploaded", "1 was on the server already");
        trashed.uploads.already = 5;
        trashed.uploads.trashed = 5;
        is(&trashed, "0 files uploaded", "");
        // What failed can be tried again.
        let mut failed = facts(5, 5, 0);
        failed.uploads.done = 4;
        failed.uploads.failed.push(FailedUpload {
            target_path: "2026/a.JPG".to_owned(),
            error: "missing".to_owned(),
        });
        assert_eq!(told(&failed).2, Button::TryAgain);
    }

    /// The line over the Log, and the notification of an error that stays.
    #[test]
    fn a_status_is_told_over_the_log_and_an_error_that_stays_once() {
        let bad = Status::Blocked(ImmichError::BadKey);
        let later = Status::Later(ImmichError::Unreachable("x".to_owned()));
        let running = Status::Running { speed: None };
        let line = |status: &Status| line_text(status, (128, 140));
        assert_eq!(
            line(&running).as_deref(),
            Some("Uploading to Immich: 128 of 140")
        );
        assert_eq!(line_text(&running, (0, 0)), None);
        assert_eq!(line(&Status::Idle), None);
        assert_eq!(
            line(&Status::Waiting(Wait::Power)),
            Some(wait_text(Wait::Power))
        );
        assert_eq!(line(&bad), status_text(&bad));
        let quiet = [Status::Idle, Status::Waiting(Wait::Import), later, running];
        for status in &quiet {
            assert_eq!(notification(status, false, None), None);
        }
        assert_eq!(
            notification(&bad, false, None).as_deref(),
            Some("Immich did not accept the API key")
        );
        assert_eq!(notification(&bad, true, None), None);
        assert_eq!(notification(&bad, false, Some(&bad)), None);
        assert!(notification(&Status::NoKey, false, Some(&bad)).is_some());
        let locked = Status::Keyring(KeyringError::NotUnlocked);
        assert_eq!(
            notification(&locked, false, None).as_deref(),
            Some("The keyring was not unlocked")
        );
    }

    #[test]
    fn files_that_wait_say_why_and_what_can_be_done() {
        let with = |status: Status| {
            let mut facts = facts(140, 0, 0);
            facts.status = status;
            let (title, subtitle, button) = told(&facts);
            assert_eq!(title, "140 files wait for the upload");
            (subtitle, button)
        };
        assert_eq!(with(Status::Idle), (String::new(), Button::UploadNow));
        let mut stumbled = facts(140, 139, 0);
        stumbled.uploads.tried = 1;
        assert_eq!(told(&stumbled).1, "The server failed on 1 file");
        let silent = with(Status::Later(ImmichError::Unreachable("x".to_owned())));
        assert_eq!(
            silent,
            (
                "The Immich server does not answer. The upload goes on when it does.".to_owned(),
                Button::UploadNow
            )
        );
        let permission = ImmichError::MissingPermission("asset.upload".to_owned());
        assert_eq!(
            with(Status::Blocked(permission)),
            (
                "The API key does not have the permission “asset.upload”. \
                 Grant it in Immich: Account Settings → API Keys"
                    .to_owned(),
                Button::Preferences
            )
        );
        assert_eq!(
            with(Status::Blocked(ImmichError::BadKey)).1,
            Button::Preferences
        );
        assert_eq!(
            with(Status::Blocked(ImmichError::NoSpace)).1,
            Button::UploadNow
        );
        let old = crate::immich::Version { major: 2, minor: 7 };
        assert_eq!(
            with(Status::Blocked(ImmichError::TooOld(old))).1,
            Button::None
        );
        assert_eq!(with(Status::NoKey).1, Button::Preferences);
        for (error, text) in [
            (KeyringError::NotUnlocked, "The keyring was not unlocked"),
            (
                KeyringError::Failed("no service".to_owned()),
                "Cannot read the key from the keyring",
            ),
        ] {
            let told = (text.to_owned(), Button::UploadNow);
            assert_eq!(with(Status::Keyring(error)), told);
        }
        for wait in [Wait::Import, Wait::Rename, Wait::Power, Wait::Metered] {
            assert_eq!(with(Status::Waiting(wait)), (wait_text(wait), Button::None));
        }
        // The disk of the copies is unplugged, whatever else goes on.
        let mut away = facts(140, 0, 0);
        away.away = Some("/mnt/photos".to_owned());
        for status in [Status::Idle, Status::Running { speed: None }] {
            away.status = status;
            away.outside_pass = true;
            assert_eq!(told(&away).1, "Folder “/mnt/photos” is not available.");
            assert_eq!(told(&away).2, Button::UploadNow);
        }
        // No server, or another one than they wait for.
        let mut none = facts(3, 0, 0);
        none.server = None;
        assert_eq!(told(&none).2, Button::Preferences);
        let mut other = facts(3, 0, 0);
        other.server = Some("https://other.example.org".to_owned());
        assert_eq!(told(&other).1, format!("They wait for {SERVER}"));
        assert_eq!(told(&other).2, Button::UploadNow);
    }

    /// A pass goes to the server of the settings: files that wait for
    /// another one, or with none set, say the same while it is under way.
    #[test]
    fn files_that_wait_for_another_server_say_so_during_a_pass() {
        let mut other = facts(3, 0, 0);
        other.server = Some("https://other.example.org".to_owned());
        let idle = told(&other);
        other.status = Status::Running { speed: None };
        assert_eq!(told(&other), idle);
        assert_eq!(idle.1, format!("They wait for {SERVER}"));
        let mut none = facts(3, 0, 0);
        none.server = None;
        let idle = told(&none);
        none.status = Status::Running { speed: None };
        assert_eq!(told(&none), idle);
        assert_eq!(idle.2, Button::Preferences);
    }

    /// While a pass that has none of the files of an import is under way,
    /// they wait in the queue, those the server failed on too, and nothing
    /// can be done; a pass that has some tells how far they got.
    #[test]
    fn files_a_pass_under_way_does_not_have_wait_in_the_queue() {
        let mut facts = facts(2, 0, 0);
        facts.status = Status::Running {
            speed: Some(2_700_000),
        };
        facts.outside_pass = true;
        let queued = (
            "2 files wait for the upload".to_owned(),
            "Waiting in queue".to_owned(),
            Button::None,
        );
        assert_eq!(told(&facts), queued);
        facts.uploads.tried = 1;
        assert_eq!(told(&facts), queued);
        facts.outside_pass = false;
        assert!(matches!(state_of(&facts), State::Uploading { .. }));
    }

    /// An import made before there was a server can be uploaded from the
    /// Log; on its summary nothing is said.
    #[test]
    fn an_older_import_can_be_uploaded_from_the_log() {
        let mut facts = facts(0, 0, 0);
        facts.uploads.others = 140;
        assert_eq!(state_of(&facts), State::Nothing);
        facts.in_log = true;
        assert_eq!(state_of(&facts), State::Offer(140));
        assert_eq!(offer_text(140), "Upload 140 Files to Immich");
        facts.server = None;
        assert_eq!(state_of(&facts), State::Nothing);
        facts.server = Some(SERVER.to_owned());
        facts.uploads.others = 0;
        assert_eq!(state_of(&facts), State::Nothing);
    }

    /// An album named after the session alone is none for the files of a
    /// session without a name.
    #[test]
    fn files_whose_album_has_no_name_are_told() {
        let uploads = |album: Option<&str>| ImportUploads {
            album: album.map(ToOwned::to_owned),
            no_session: 3,
            ..facts(5, 5, 0).uploads
        };
        assert_eq!(files_without_album(&uploads(Some("{session}"))), 3);
        assert_eq!(files_without_album(&uploads(Some("{session} -"))), 3);
        for named in ["{date} {session}", "Photos {session}", "Photos"] {
            assert_eq!(files_without_album(&uploads(Some(named))), 0, "{named}");
        }
        assert_eq!(files_without_album(&uploads(None)), 0);
        assert_eq!(
            no_album_text(1),
            "1 file will not be added to an album because the album name is empty"
        );
        assert_eq!(
            no_album_text(3),
            "3 files will not be added to an album because the album name is empty"
        );
    }

    /// Once the rest is done, the files that are not in their album are
    /// told, with the reason.
    #[test]
    fn files_that_are_not_in_their_album_are_told() {
        let mut facts = facts(5, 5, 0);
        assert_eq!(album_texts(&facts), None);
        facts.uploads.to_album = 3;
        let title = "3 files are not in their album".to_owned();
        assert_eq!(album_texts(&facts), Some((title.clone(), String::new())));
        let missing = ImmichError::MissingPermission("album.read".to_owned());
        facts.album = Some(missing);
        assert_eq!(
            album_texts(&facts),
            Some((
                title,
                "The API key does not have the permission “album.read”. \
                 Grant it in Immich: Account Settings → API Keys"
                    .to_owned()
            ))
        );
        facts.status = Status::Running { speed: None };
        assert_eq!(album_texts(&facts), None);
        facts.status = Status::Idle;
        facts.uploads.waiting = 1;
        assert_eq!(album_texts(&facts), None);
    }

    /// Pairs that are not stacked are told the same way, with a reason of
    /// their own.
    #[test]
    fn pairs_that_are_not_stacked_are_told() {
        let mut facts = facts(5, 5, 0);
        facts.album = Some(ImmichError::BadKey);
        assert_eq!(stack_texts(&facts), None);
        facts.uploads.to_stack = 1;
        let missing = ImmichError::MissingPermission("stack.create".to_owned());
        facts.stacks = Some(missing);
        assert_eq!(
            stack_texts(&facts),
            Some((
                "1 RAW+JPG pair is not stacked".to_owned(),
                "The API key does not have the permission “stack.create”. \
                 Grant it in Immich: Account Settings → API Keys"
                    .to_owned()
            ))
        );
        assert_eq!(album_texts(&facts), None);
        facts.uploads.to_stack = 2;
        let (title, _) = stack_texts(&facts).unwrap();
        assert_eq!(title, "2 RAW+JPG pairs are not stacked");
        facts.uploads.waiting = 1;
        assert_eq!(stack_texts(&facts), None);
    }

    #[test]
    fn a_file_that_was_not_uploaded_says_why() {
        let texts: Vec<String> = [
            "missing",
            "changed",
            "unreadable",
            "unsupported",
            "too_large",
        ]
        .iter()
        .map(|error| {
            let (text, detail) = failed_texts(error);
            assert_eq!(detail, None);
            text
        })
        .collect();
        assert_eq!(texts[1], "The copy changed since the import");
        assert_eq!(texts[4], "The file is too large for the server");
        let (text, detail) = failed_texts("refused: 400 bad name");
        assert_eq!(text, "Immich refused the file");
        assert_eq!(detail.as_deref(), Some("400 bad name"));
        assert!(!texts.contains(&text));
    }
}
