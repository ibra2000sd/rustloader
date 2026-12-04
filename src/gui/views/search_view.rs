//! Search: torrents from the sources in `crate::search`, each with what the
//! source says about it. A result's "Add" takes its link to New Download,
//! where its files are shown before anything is downloaded.

use crate::gui::app::{Message, SearchPage, SourceAnswer};
use crate::gui::components::torrent_files::size;
use crate::gui::components::ui::{self, action, small_action, Kind};
use crate::gui::icons::Icon;
use crate::gui::theme;
use crate::search::{self, SearchResult};
use iced::widget::{checkbox, column, container, pick_list, row, scrollable, text, text_input};
use iced::widget::{Column, Space};
use iced::{Alignment, Element, Length};

const ANYTHING: &str = "Anything";

pub fn search_view(page: &SearchPage) -> Element<'static, Message> {
    let header = column![
        text("Search")
            .size(24)
            .font(theme::FONT_UI_SEMIBOLD)
            .style(theme::fg_1()),
        text(
            "Torrents from sources that publish what they hold. Nothing is looked up \
             until you search, and nothing downloads until you add it."
        )
        .size(13)
        .style(theme::fg_3()),
    ]
    .spacing(4);

    let kinds: Vec<&'static str> = std::iter::once(ANYTHING)
        .chain(search::Kind::ALL.map(search::Kind::label))
        .collect();
    let bar = row![
        text_input("A film, a dataset, a Linux release…", &page.words)
            .on_input(Message::SearchWordsChanged)
            .on_submit(Message::SearchSubmitted)
            .size(14)
            .padding(12)
            .width(Length::Fill)
            .style(iced::theme::TextInput::Custom(Box::new(theme::InputStyle))),
        pick_list(
            kinds,
            Some(page.kind.map_or(ANYTHING, search::Kind::label)),
            Message::SearchKindPicked
        )
        .width(Length::Fixed(130.0))
        .text_size(14)
        .padding([9, 12])
        .style(theme::pick_list_style()),
        action(
            Icon::Search,
            "Search",
            Kind::Primary,
            Some(Message::SearchSubmitted)
        ),
    ]
    .spacing(8)
    .align_items(Alignment::Center);

    let tick = |label: String, on: bool| {
        checkbox(label, on)
            .text_size(13)
            .size(15)
            .spacing(8)
            .style(theme::checkbox_style())
    };
    let mut sources = row![].spacing(18).align_items(Alignment::Center);
    for source in search::PROVIDERS {
        sources = sources.push(
            tick(source.name.to_string(), !page.off.contains(source.id))
                .on_toggle(move |on| Message::SearchSourceToggled(source.id, on)),
        );
    }
    let declaring: Vec<&str> = search::PROVIDERS
        .iter()
        .filter(|source| source.capabilities.licences)
        .map(|source| source.name)
        .collect();
    let licences = tick(
        format!(
            "Only items that declare an open licence ({})",
            declaring.join(", ")
        ),
        page.open_licence_only,
    )
    .on_toggle(Message::SearchOpenLicenceToggled);

    let body: Element<'static, Message> = if page.answers.is_empty() {
        about_the_sources()
    } else {
        let mut found = column![].spacing(18);
        for answer in &page.answers {
            found = found.push(source_section(page, answer));
        }
        // Room on the right for the scrollbar, clear of the cards.
        scrollable(container(found).padding([0, 12, 0, 0]))
            .width(Length::Fill)
            .height(Length::Fill)
            .style(iced::theme::Scrollable::Custom(Box::new(
                theme::ScrollableStyle,
            )))
            .into()
    };

    let content = column![header, bar, sources, licences, body]
        .spacing(12)
        .padding([12, 12])
        .width(Length::Fill)
        .height(Length::Fill);

    container(content)
        .width(Length::Fill)
        .height(Length::Fill)
        .style(iced::theme::Container::Custom(Box::new(
            theme::WindowContainer,
        )))
        .into()
}

/// Before the first search: what each source holds, who answers for it, and
/// what a search tells it.
fn about_the_sources() -> Element<'static, Message> {
    let mut sources = column![].spacing(14);
    for source in search::PROVIDERS {
        sources = sources.push(
            column![
                ui::heading(Icon::Globe, source.name),
                text(source.holds).size(13).style(theme::fg_2()),
                text(if source.capabilities.sends_words {
                    "A search sends your words to it."
                } else {
                    "Its list is fetched and searched on this Mac; your words are not sent."
                })
                .size(12)
                .style(theme::fg_3()),
            ]
            .spacing(5),
        );
    }
    scrollable(
        container(sources)
            .width(Length::Fill)
            .padding(18)
            .style(iced::theme::Container::Custom(Box::new(theme::QuietCard))),
    )
    .width(Length::Fill)
    .height(Length::Fill)
    .style(iced::theme::Scrollable::Custom(Box::new(
        theme::ScrollableStyle,
    )))
    .into()
}

/// One source's results, or why it has none.
fn source_section(page: &SearchPage, answer: &SourceAnswer) -> Column<'static, Message> {
    let source = answer.source;
    let count = match answer.results.len() {
        0 if answer.waiting => "Searching…".to_string(),
        0 => String::new(),
        1 => "1 result".to_string(),
        n if answer.more => format!("First {n} results"),
        n => format!("{n} results"),
    };
    let mut section = column![row![
        ui::heading(Icon::Globe, source.name),
        Space::with_width(Length::Fill),
        text(count).size(12).style(theme::fg_3()),
    ]
    .align_items(Alignment::Center)]
    .spacing(8);

    for result in &answer.results {
        section = section.push(result_card(result, source.capabilities.licences));
    }
    if let Some(why) = &answer.failed {
        section = section.push(
            text(format!("Couldn't search {}: {why}", source.name))
                .size(13)
                .shaping(theme::SHAPING_CONTENT)
                .style(theme::danger_400()),
        );
    } else if answer.results.is_empty() && !answer.waiting {
        let kind = page.asked.as_ref().and_then(|asked| asked.kind);
        let none = match kind {
            Some(kind) if !source.capabilities.kinds.contains(&kind) => {
                format!(
                    "{} holds nothing of the kind \"{}\".",
                    source.name,
                    kind.label()
                )
            }
            _ => "Nothing found for these words.".to_string(),
        };
        section = section.push(text(none).size(13).style(theme::fg_3()));
    }
    if answer.more {
        section = section.push(small_action(
            Icon::ChevronDown,
            if answer.waiting {
                "Loading…"
            } else {
                "More results"
            },
            Kind::Secondary,
            (!answer.waiting).then_some(Message::SearchMore(source.id)),
        ));
    }
    section
}

/// A result's facts on one line, as far as its source gave them.
pub fn facts(result: &SearchResult, source_declares_licences: bool) -> String {
    let licence = match &result.licence {
        Some(licence) => Some(licence.clone()),
        None => source_declares_licences.then(|| "No licence declared".to_string()),
    };
    [
        result.kind.map(str::to_string),
        result.size.map(size),
        result.published.clone(),
        result.by.clone(),
        licence,
    ]
    .into_iter()
    .flatten()
    .collect::<Vec<_>>()
    .join(" · ")
}

fn result_card(result: &SearchResult, source_declares_licences: bool) -> Element<'static, Message> {
    let mut words = column![
        text(result.title.clone())
            .size(14)
            .font(theme::FONT_UI_SEMIBOLD)
            .shaping(theme::SHAPING_CONTENT)
            .style(theme::fg_1()),
        text(facts(result, source_declares_licences))
            .size(12)
            .shaping(theme::SHAPING_CONTENT)
            .style(theme::fg_2()),
    ]
    .spacing(4)
    .width(Length::Fill);
    if let Some(about) = &result.about {
        words = words.push(
            text(about.clone())
                .size(12)
                .shaping(theme::SHAPING_CONTENT)
                .style(theme::fg_3()),
        );
    }
    container(
        row![
            words,
            column![
                small_action(
                    Icon::NewDownload,
                    "Add",
                    Kind::Primary,
                    Some(Message::SearchAdd(result.link.as_str().to_string())),
                ),
                small_action(
                    Icon::ExternalLink,
                    "Page",
                    Kind::Ghost,
                    Some(Message::SearchOpenPage(result.page.clone())),
                ),
            ]
            .spacing(6)
            .align_items(Alignment::End),
        ]
        .spacing(14)
        .align_items(Alignment::Center),
    )
    .padding(14)
    .width(Length::Fill)
    .style(iced::theme::Container::Custom(Box::new(
        theme::GlassContainer,
    )))
    .into()
}
