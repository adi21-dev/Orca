# P3 CPU benchmark

Copy the [manifest example](./p3-benchmark-manifest.example.json) alongside an authorized local audio clip and GGUF model. Fill in the hashes, audio provenance, model release and license. Relative file paths resolve against the manifest directory. Leave out the reference for measurements without ground-truth text.

From `src-tauri`, run:

```powershell
cargo run --offline --release --bin benchmark-final -- C:\path\to\manifest.json
```

The JSON report contains input hashes, effective backend, model and session load time, audio preparation time, inference time, real-time factor and the process's Windows peak working set. The peak includes audio preparation and the runtime. Real-time factor divides inference time by clip duration. Word error rate uses case-insensitive whitespace-delimited words with punctuation retained. Treat empty references as unscored and check the count of nonempty regions for silence clips.

For comparisons, record the commit, Windows version, CPU, build profile and exact model revision. Repeat with the same model and clips. Record cold and warm runs separately. Keep private audio and reference text outside the repository.

## Initial smoke result

A Windows development build used transcribe-cpp 0.5.1, the local Whisper Base English Q5_K_M development artifact and a 2.90-second synthetic English clip. FFmpeg Flite generated the line “Please review the meeting notes before Friday” with the `slt` voice.

| Measure | Observation |
| --- | --- |
| Backend | CPU |
| Available logical CPUs | 16 |
| Preparation | 0.019 s |
| Model and session load | 0.109 s |
| Inference | 1.344 s |
| Real-time factor | 0.463 |
| Peak working set | 141,946,880 bytes |
| Word error rate | 0.0 on this clip |

Model digest `549e6e991588cd748dc6bf53b8fe47629dc08ed9038b8955270ee98fbc5e4c54`. The local model still needs a reviewed source and license before inclusion in a managed catalog. English and Hindi corpus baselines, real Silero runs, resource presets and accelerator comparisons remain open.

## Live speech and speaker smoke checks

Run from `src-tauri` with `cargo test --offline --lib live_bench -- --ignored --nocapture --test-threads=1`.
Use `target/priority-bench` or set `ORCA_BENCH_DIR` to a fixture folder. Place the catalog files for Moonshine Streaming Tiny Q8, Silero VAD v6.2 and streaming Sortformer v2.1 Q8 there using their catalog filenames. The runner verifies each model digest before loading it.

The two WAV files are synthetic English speech generated with Windows System.Speech.Synthesis.SpeechSynthesizer, default rate and SetOutputToWaveFile. Use Microsoft Zira Desktop for `english.wav` ("Please review the meeting notes before Friday.") and Microsoft David Desktop for `second.wav` ("I will send you the new report this afternoon."). The reference for word scoring includes punctuation. The clips used for this run had SHA-256 digests `c1e83b47e590262026176afdf690ec95aa424d32f4e790808a4e2929ac24be80` and `e5c5a70165f5d0524bdbeb3a1e9dbec4f2cf94fbbe3a5637145987d6198a28e9` respectively.

### Windows debug run with transcribe-cpp 0.6.0

| Requested backend | Feed interval | First partial | Worst delay from scheduled feed | Non-prefix revisions |
| --- | ---: | ---: | ---: | ---: |
| CPU | 250 ms | 584 ms | 133 ms | 6 |
| CPU | 500 ms | 571 ms | 115 ms | 2 |
| CPU | 1,000 ms | 1,071 ms | 139 ms | 1 |
| Auto (selected CPU) | 250 ms | 610 ms | 112 ms | 6 |

All four final outputs matched the seven-word reference. The clock starts at simulated playback after model loading. These figures exclude device capture, segmentation, IPC and UI rendering. Auto selected CPU, so the run gives no GPU speedup or forced backend-failure measurement.

Silero found one region in the first clip in 6.2 ms and none in three seconds of silence. Sortformer returned two labels and separated all three repeated voice pairs in both the sequential and one-second overlap mixes. **Neither run produced simultaneous labels at any of the three sampled midpoints.** The overlap is measured from clip boundaries, which can include trailing silence. This measures a few sample points on repeated synthetic voices. Real overlap, multilingual accuracy and diarization error rate require independently labeled audio.
