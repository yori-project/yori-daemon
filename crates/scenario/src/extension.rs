//! What an end adds to a world (what the core leaves to the ends):
//! at most one value of each type, made on first use
//! ([`World::extension`]). The world ends each with itself: finished in
//! [`World::finish`], once its machines have stopped and its network and LAN
//! are closed, newest first, before its watchdog finishes; and killed on its
//! abort path, a world dropped unfinished, once its people have left and its
//! servers are killed, before its machines are. Every process an extension
//! starts is guarded by the world's watchdog, as machines' daemons are.

use crate::World;
use anyhow::Result;
use futures_util::future::BoxFuture;
use std::any::{Any, TypeId};

/// A value an end keeps in a world, at most one of each type.
pub trait Extension: Any + Send + Sync {
    /// End what it started, waiting as long as that takes: the world is
    /// finishing.
    fn finish(&mut self) -> BoxFuture<'_, Result<()>> {
        Box::pin(async { Ok(()) })
    }

    /// End what it started at once, without waiting: the world was dropped
    /// unfinished.
    fn kill_now(&mut self) {}
}

/// A world's extensions, in the order they were made.
#[derive(Default)]
pub(crate) struct Extensions(Vec<(TypeId, Box<dyn Extension>)>);

impl Extensions {
    /// Finish each, newest first: the first error, after every one is
    /// finished.
    pub(crate) async fn finish(&mut self) -> Result<()> {
        let mut first_error = None;
        for (_, extension) in self.0.iter_mut().rev() {
            if let Err(e) = extension.finish().await {
                first_error.get_or_insert(e);
            }
        }
        first_error.map_or(Ok(()), Err)
    }

    /// Kill each at once, newest first.
    pub(crate) fn kill_now(&mut self) {
        for (_, extension) in self.0.iter_mut().rev() {
            extension.kill_now();
        }
    }
}

impl World {
    /// This world's `T`, made now if it has none yet.
    pub fn extension<T: Extension + Default>(&mut self) -> &mut T {
        let extensions = &mut self.extensions().0;
        let at = match extensions.iter().position(|(id, _)| *id == TypeId::of::<T>()) {
            Some(at) => at,
            None => {
                extensions.push((TypeId::of::<T>(), Box::new(T::default())));
                extensions.len() - 1
            }
        };
        let extension: &mut dyn Any = extensions[at].1.as_mut();
        extension.downcast_mut::<T>().expect("an extension is stored under its own type")
    }
}

#[cfg(test)]
mod tests;
