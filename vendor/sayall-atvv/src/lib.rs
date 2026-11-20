//! Selected unchanged SayAll modules; see LICENSE and the repository attribution.
pub mod adpcm;
pub mod atvv;
pub mod frame;
pub mod pcm;
pub mod pipeline;
pub mod voice;

pub use adpcm::{ImaAdpcmDecoder, NibbleOrder};
pub use atvv::{AtvvCapabilities, AtvvCommand, AtvvControlEvent, AtvvError, AtvvUuids};
pub use frame::FrameAccumulator;
pub use pcm::{normalize_gain_db, process_pcm};
pub use pipeline::{AtvvVoicePipeline, PipelineError, PipelineOutput};
pub use voice::{VoiceSession, VoiceSessionError, VoiceSessionEvent, VoiceSessionState};
