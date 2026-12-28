//! Run the desktop isolation regression without compiling GPUI.
#![cfg(windows)]
use audio_actual as anlg_audio_actual;
use audio_actual::{RecordingSource, select_recording_source};
use futures_util::StreamExt;
use std::{sync::Arc, time::Duration};

include!("shared/klein_two_tones.rs");
