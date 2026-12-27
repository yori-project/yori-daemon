//! Microphone pass-through (M10i) in major one.

use super::areas::{Area, Taken};
use crate::mic::{
    MAX_MIC_AUDIO_PAYLOAD, MIC_CHANNELS, MIC_SAMPLE_RATE, MIC_TOKEN_LEN, MicAudio, MicCodec, MicStart, MicStarted,
    MicStopReason,
};
use crate::wire::yori::client::m1 as wire;
use crate::{ClientMsg, ServerMsg};
use anyhow::{Result, bail, ensure};
use bytes::Bytes;
use wire::from_daemon::Message as FromDaemon;
use wire::to_daemon::Message as ToDaemon;

pub(super) const AREA: Area = Area {
    asked,
    ask,
    told,
    tell,
    #[cfg(test)]
    carries: super::areas::Carries {
        requests: &["MicStart", "MicStop", "MicAudio"],
        to_clients: &["MicStarted", "MicStopped", "MicRecording"],
    },
    ..Area::BARE
};

fn asked(id: u64, case: ToDaemon) -> Taken<ClientMsg, ToDaemon> {
    match case {
        ToDaemon::MicStart(m) => Taken::Mine(start_of(m).map(|start| ClientMsg::MicStart { id, start })),
        ToDaemon::MicStop(_) => Taken::Mine(Ok(ClientMsg::MicStop { id })),
        ToDaemon::MicAudio(a) => Taken::Mine(audio_of(a).map(ClientMsg::MicAudio)),
        other => Taken::Not(other),
    }
}

fn ask(msg: &ClientMsg) -> Option<ToDaemon> {
    match msg {
        ClientMsg::MicStart { start, .. } => Some(ToDaemon::MicStart(wire::MicStart {
            codec: wire_codec(start.codec).into(),
            sample_rate: start.sample_rate,
            channels: start.channels,
        })),
        ClientMsg::MicStop { .. } => Some(ToDaemon::MicStop(wire::MicStop {})),
        ClientMsg::MicAudio(a) => {
            Some(ToDaemon::MicAudio(wire::MicAudio { stream_id: a.stream_id, seq: a.seq, payload: a.payload.to_vec() }))
        }
        _ => None,
    }
}

fn told(id: u64, case: FromDaemon) -> Taken<ServerMsg, FromDaemon> {
    match case {
        FromDaemon::MicStarted(m) => Taken::Mine(started_of(m).map(|started| ServerMsg::MicStarted { id, started })),
        FromDaemon::MicStopped(m) => Taken::Mine(reason_of(m.reason).map(|reason| ServerMsg::MicStopped { reason })),
        FromDaemon::MicRecording(m) => Taken::Mine(Ok(ServerMsg::MicRecording { recording: m.recording })),
        other => Taken::Not(other),
    }
}

fn tell(msg: &ServerMsg) -> Option<FromDaemon> {
    match msg {
        ServerMsg::MicStarted { started, .. } => Some(FromDaemon::MicStarted(wire::MicStarted {
            stream_id: started.stream_id,
            token: started.token.to_vec(),
            control_generation: started.control_generation,
            alsa_pulse_plugin: started.alsa_pulse_plugin,
            shared_machine_editors: started.shared_machine_editors,
        })),
        ServerMsg::MicStopped { reason } => {
            Some(FromDaemon::MicStopped(wire::MicStopped { reason: wire_reason(*reason).into() }))
        }
        ServerMsg::MicRecording { recording } => {
            Some(FromDaemon::MicRecording(wire::MicRecording { recording: *recording }))
        }
        _ => None,
    }
}

fn start_of(m: wire::MicStart) -> Result<MicStart> {
    let codec = match wire::MicCodec::try_from(m.codec) {
        Ok(wire::MicCodec::Opus) => MicCodec::Opus,
        Ok(wire::MicCodec::Unspecified) | Err(_) => bail!("unsupported microphone codec ({})", m.codec),
    };
    ensure!(m.sample_rate == MIC_SAMPLE_RATE, "unsupported microphone sample rate {}", m.sample_rate);
    ensure!(m.channels == MIC_CHANNELS, "unsupported microphone channel count {}", m.channels);
    Ok(MicStart { codec, sample_rate: m.sample_rate, channels: m.channels })
}

fn wire_codec(codec: MicCodec) -> wire::MicCodec {
    match codec {
        MicCodec::Opus => wire::MicCodec::Opus,
    }
}

fn audio_of(a: wire::MicAudio) -> Result<MicAudio> {
    ensure!(!a.payload.is_empty(), "empty microphone audio frame");
    ensure!(
        a.payload.len() <= MAX_MIC_AUDIO_PAYLOAD,
        "microphone audio frame of {} bytes exceeds {MAX_MIC_AUDIO_PAYLOAD}",
        a.payload.len()
    );
    Ok(MicAudio { stream_id: a.stream_id, seq: a.seq, payload: Bytes::from(a.payload) })
}

fn started_of(m: wire::MicStarted) -> Result<MicStarted> {
    let token: [u8; MIC_TOKEN_LEN] = m
        .token
        .try_into()
        .map_err(|v: Vec<u8>| anyhow::anyhow!("mic token must be {MIC_TOKEN_LEN} bytes, got {}", v.len()))?;
    Ok(MicStarted {
        stream_id: m.stream_id,
        token,
        control_generation: m.control_generation,
        alsa_pulse_plugin: m.alsa_pulse_plugin,
        shared_machine_editors: m.shared_machine_editors,
    })
}

fn reason_of(value: i32) -> Result<MicStopReason> {
    Ok(match wire::MicStopReason::try_from(value) {
        Ok(wire::MicStopReason::ControlMoved) => MicStopReason::ControlMoved,
        Ok(wire::MicStopReason::RoleChanged) => MicStopReason::RoleChanged,
        Ok(wire::MicStopReason::TakenOver) => MicStopReason::TakenOver,
        Ok(wire::MicStopReason::TerminalEnded) => MicStopReason::TerminalEnded,
        Ok(wire::MicStopReason::HelperUnavailable) => MicStopReason::HelperUnavailable,
        Ok(wire::MicStopReason::StreamLost) => MicStopReason::StreamLost,
        Ok(wire::MicStopReason::Unspecified) | Err(_) => bail!("unknown microphone stop reason ({value})"),
    })
}

fn wire_reason(reason: MicStopReason) -> wire::MicStopReason {
    match reason {
        MicStopReason::ControlMoved => wire::MicStopReason::ControlMoved,
        MicStopReason::RoleChanged => wire::MicStopReason::RoleChanged,
        MicStopReason::TakenOver => wire::MicStopReason::TakenOver,
        MicStopReason::TerminalEnded => wire::MicStopReason::TerminalEnded,
        MicStopReason::HelperUnavailable => wire::MicStopReason::HelperUnavailable,
        MicStopReason::StreamLost => wire::MicStopReason::StreamLost,
    }
}
