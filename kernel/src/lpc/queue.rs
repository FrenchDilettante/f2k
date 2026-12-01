//! A port's queue (LPCP_PORT_QUEUE's ReceiveHead): its messages in the order they were sent, linked
//! through their blocks. The semaphore its receivers wait on, and a waitable port's event, are
//! the target's (`super::target`): they live outside the LPC lock's state, at their port's index,
//! so the dispatcher can reach them by address.

use super::message::Message;
use crate::slots::{per_page, Id, KernelId, Slots};

/// A message block's name in the pool.
pub type MessageId = Id<Message>;

/// The message pool (the message zone, LpcpZone): blocks made a page at a time from the nonpaged
/// pool and kept at their peak. No cap but memory (Windows 2000's zone maximum is book
/// question 3).
pub type Messages = Slots<Message, KernelId<Message>, { per_page::<Message>() }>;

/// A queue: its first and last messages, and how many it holds.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Queue {
    head: Option<MessageId>,
    tail: Option<MessageId>,
    length: u32,
}

impl Queue {
    pub const EMPTY: Queue = Queue {
        head: None,
        tail: None,
        length: 0,
    };

    /// How many messages it holds.
    #[cfg(test)]
    pub fn len(&self) -> u32 {
        self.length
    }

    /// Whether it holds none.
    pub fn is_empty(&self) -> bool {
        self.length == 0
    }

    /// Queue `message`, a live block of `messages` on no queue, last.
    pub fn push(&mut self, messages: &mut Messages, message: MessageId) {
        if let Some(block) = messages.get_mut(message) {
            block.next = None;
        }
        match self.tail {
            Some(tail) => {
                if let Some(block) = messages.get_mut(tail) {
                    block.next = Some(message);
                }
            }
            None => self.head = Some(message),
        }
        self.tail = Some(message);
        self.length += 1;
    }

    /// Take the first message off the queue.
    pub fn pop(&mut self, messages: &mut Messages) -> Option<MessageId> {
        let head = self.head?;
        let next = messages.get_mut(head).and_then(|block| block.next.take());
        self.head = next;
        if next.is_none() {
            self.tail = None;
        }
        self.length -= 1;
        Some(head)
    }
}
