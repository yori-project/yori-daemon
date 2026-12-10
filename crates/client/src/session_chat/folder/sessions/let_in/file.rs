//! The devices let in as bytes: the body is this release's `ChatLetIn`
//! message, turned into the client's own [`LetInFile`] where it is read and
//! checked there.

use super::{DeviceLetIn, LetInFile, MachineLetIn};
use crate::file_body::fixed;
use crate::session_chat::events::ChatFileKind;
use crate::session_chat::folder::chat_file::ChatFile;
use crate::wire::yori::files::m1 as wire;
use wire::chat_let_in::machine::{Device, device::Every};

/// The devices let in.
pub(super) static CHAT_LET_IN: ChatFile<LetInFile, wire::ChatLetIn> = ChatFile::new(
    (ChatFileKind::LetIn, b"yorilets", "the devices this home let in"),
    crate::legacy::to_wire::let_in,
    from_wire,
    to_wire,
);

/// The kind as it lies on disk: at the chat folder's top.
pub(in crate::session_chat::folder) fn file_kind() -> yori_proto::keeping::FileKind {
    const AT: &[yori_proto::keeping::Step] = &[yori_proto::keeping::Step::Named(super::FILE)];
    CHAT_LET_IN.file_kind(AT)
}

fn from_wire(file: wire::ChatLetIn) -> Result<LetInFile, String> {
    let machine = |on: wire::chat_let_in::Machine| -> Result<MachineLetIn, String> {
        let devices = on.devices.into_iter().map(device).collect::<Result<_, _>>()?;
        Ok(MachineLetIn { machine: fixed(on.machine, "machines.machine")?, devices })
    };
    Ok(LetInFile { machines: file.machines.into_iter().map(machine).collect::<Result<_, _>>()? })
}

fn device(one: Device) -> Result<DeviceLetIn, String> {
    Ok(DeviceLetIn {
        device: fixed(one.device, "machines.devices.device")?,
        every: one.every.map(|every| every.except),
        sessions: one.sessions,
    })
}

fn to_wire(file: &LetInFile) -> wire::ChatLetIn {
    let device = |one: &DeviceLetIn| Device {
        device: one.device.to_vec(),
        every: one.every.clone().map(|except| Every { except }),
        sessions: one.sessions.clone(),
    };
    let machine = |on: &MachineLetIn| wire::chat_let_in::Machine {
        machine: on.machine.to_vec(),
        devices: on.devices.iter().map(device).collect(),
    };
    wire::ChatLetIn { required: Vec::new(), machines: file.machines.iter().map(machine).collect() }
}
