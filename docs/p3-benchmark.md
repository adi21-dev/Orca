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
