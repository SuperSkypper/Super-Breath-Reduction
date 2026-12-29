# Super Breath Reduction for Fairlight

## VST3 for Windows x64

Copy the whole `Super Breath Reduction.vst3` folder to
`C:\Program Files\Common Files\VST3`. Restart DaVinci Resolve when convenient, then
check **Preferences > System > Audio Plugins** if the effect does not appear.
On the Fairlight page, add **Super Breath Reduction** to a mono or stereo
dialogue track from the audio effects list. The VST3 has no FFmpeg dependency.

**Gain** is the gain change inside a detected breath. At 0 dB the delay remains
but no attenuation is applied. It defaults to
**−30 dB** and can be set between −48 and 0 dB. Both channels receive the
same gain envelope. The plugin uses a rolling analysis window and reports
2.5 seconds of lookahead latency to the host. Use it on recorded dialogue
during editing and mixing. Live input monitoring incurs the lookahead delay.

The VST3 supports mono and stereo at standard sample rates from 16 to 384 kHz
divisible by 50. The control uses the host's generic parameter editor.
Detection is automatic and depends on nearby voiced dialogue.

### Build and test

From the project directory, run:

    cargo build --manifest-path vst3/Cargo.toml --release --locked
    cargo test --manifest-path vst3/Cargo.toml --release --locked

For a Windows GNU Rust toolchain, put the MinGW toolchain on PATH. Copy
`vst3/target/release/super_breath_reduction_vst3.dll` to
`Super Breath Reduction.vst3/Contents/x86_64-win/Super Breath Reduction.vst3`.
The shared detector and gain ramp are in `src/breath.rs`.

## External Audio Process


Windows tool for DaVinci Resolve Fairlight. It reuses the Super Editor breath detector and gain envelope in Fairlight's External Audio Process workflow.

### Setup

1. Build with `cargo build --release --locked` or use the supplied `super-breath-reduction.exe`.
2. Install FFmpeg and ensure `ffmpeg.exe` is on the PATH inherited by Resolve. Restart Resolve after changing PATH.
3. Open **Preferences > System > Audio Plugins > Setup External Audio Processes**. Add the executable with the name **Super Breath Reduction** and choose **Command Line**.
4. Save. In Fairlight, right-click a dialogue audio clip and choose **External Audio Process > Super Breath Reduction**.

### Review and apply

The review window lists candidate intervals in seconds from the start of the working clip. Clear the checkbox for any interval you want to keep. Set **Reduction** between 6 and 48 dB (default 30 dB) and choose **Apply to clip**. **Cancel** closes the window without writing changes.

The tool processes the WAV copy passed by Fairlight. Fairlight can add the processed copy as an audio layer over the original. The tool keeps the working file's sample rate, channels, sample count and WAV metadata. It supports RIFF WAV with 16-, 24- or 32-bit PCM or 32-bit float samples. Use it on isolated dialogue for best results. The detector uses the surrounding voiced audio to identify candidate breaths, and attenuation fades in and out over up to 15 ms.

[DaVinci Resolve Fairlight manual](https://docs.imaster.org/davinci-resolve-21-manual/part-13-fairlight/ch.-175-editing-basics-in-the-fairlight-page)
