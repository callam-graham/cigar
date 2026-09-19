//! Translate ordered core effects into Iced's native clipboard operations.
use cigar_core::frontend::ClipboardRequest;
use iced::Task;

use crate::Message;

pub fn tasks(requests: Vec<ClipboardRequest>) -> Task<Message> {
    requests.into_iter().fold(Task::none(), |task, request| {
        let next = match request {
            ClipboardRequest::WriteText(text) => iced::clipboard::write(text),
            ClipboardRequest::ReadText { request_id } => {
                iced::clipboard::read().map(move |text| Message::ClipboardRead { request_id, text })
            }
        };
        // Keep writes and reads in their original order, including macro replay.
        task.chain(next)
    })
}
