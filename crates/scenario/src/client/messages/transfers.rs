//! A command's or a file's transfer: opened, fed and ended.

use super::super::replies::{Reply, Transfer, TransferEnd};
use super::super::view::View;
use yori_proto::{self as proto, ServerMsg, Stream};

impl View {
    /// The transfer on `channel` opened or ended, or fed by the rest.
    pub(super) fn transfer_told(&mut self, channel: u16, msg: ServerMsg) {
        match msg {
            ServerMsg::ExecStarted { id } | ServerMsg::Ready { id } => {
                let credit = i64::from(proto::CHANNEL_CREDIT);
                self.transfers.insert(id, Transfer { channel: Some(channel), credit, ..Transfer::default() });
                self.reply(Some(id), Reply::Opened);
            }
            ServerMsg::Reading { id, file } => {
                self.transfers.insert(id, Transfer { channel: Some(channel), file: Some(file), ..Transfer::default() });
                self.reply(Some(id), Reply::Opened);
            }
            ServerMsg::ExecEnded(end) => self.ended_transfer(channel, TransferEnd::Exec(end)),
            ServerMsg::ReadEnded { cut } => self.ended_transfer(channel, TransferEnd::Read { cut }),
            ServerMsg::Written { file } => self.ended_transfer(channel, TransferEnd::Written(file)),
            ServerMsg::Failed { message, .. } => {
                // A refusal too, for `is_refused`.
                self.reply(None, Reply::Error(message.clone()));
                self.ended_transfer(channel, TransferEnd::Failed(message));
            }
            fed => self.transfer_fed(channel, fed),
        }
    }

    /// The transfer on `channel` given output, data or credit.
    fn transfer_fed(&mut self, channel: u16, msg: ServerMsg) {
        let Some(t) = self.transfer_on(channel) else { return };
        match msg {
            ServerMsg::ExecOutput { stream: Stream::Stdout, bytes } | ServerMsg::Data(bytes) => {
                t.stdout.extend_from_slice(&bytes)
            }
            ServerMsg::ExecOutput { stream: Stream::Stderr, bytes } => t.stderr.extend_from_slice(&bytes),
            ServerMsg::Credit { bytes } => t.credit += i64::from(bytes),
            _ => unreachable!("only a transfer's output, data and credit feed it"),
        }
    }
}
