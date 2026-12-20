# P1 capture protection plan

This plan refers to P1 in the prioritized implementation plan (capture hardening), which corresponds to Phase 2 / M2 in [the V2 roadmap](./todo.md). P1 is complete only when its acceptance cases have been implemented and validated on Windows devices.

1. **Isolate live preview from capture.** Bound the preview queue; keep recording on worker failure or overload; notify users when preview text may be incomplete. Validate worker failure, a full queue, shutdown and capture under load. The bounded queue and user warning are implemented; extended capture testing remains open.
2. **Preserve original audio.** The chosen default is native WAV originals. Separate device-format WAV streams are now retained alongside the existing derived transcription audio, with numbered parts for long files and a format manifest. Capture uses a shared active-time timeline and fills source gaps with silence. Validate device formats, timing, sample integrity, disk use and compatibility with existing recordings on real devices.
3. **Harden crash recovery.** Validate checkpointing and repair against real termination and power-loss scenarios; expose an understandable recovery outcome and protect active recordings with leases.
4. **Recover devices and timeline gaps.** Each source retries independently, follows the Windows default when selected, and reopens after a prolonged interruption. Capture logs device changes and gaps in the meeting folder. Time spent suspended or paused is excluded from the active timeline. Test physical unplug/replug, default changes and Bluetooth transitions.
5. **Complete disk protection.** Configurable warning and stop thresholds and a recording-time warning are implemented. Test real disks filling during capture and finalization, and verify warnings and recovery under load.
6. **Complete recording controls and metadata.** Markers with optional notes are saved against the captured-audio timeline and listed on saved meetings; downmixed source peak meters and basic quiet/near-full-scale warnings are displayed during capture. The sidebar, window title and tray tooltip show the recording state. The tray menu and optional Ctrl+Alt+F1 through F11 shortcuts control recording and markers. Title and tag edits are available during capture. Completed captures record native part sizes and checksums, elapsed and active duration, and the app version. Validate these workflows on Windows hardware.
7. **Run P1 acceptance tests.** Validate pause/resume timing, crash recovery, device loss, long recordings, storage exhaustion and processing load. Run V1 capture criteria once their authoritative definitions are recovered.

Run these Windows acceptance cases before closing P1:

- Record with both sources. Unplug one endpoint, leave the other playing, then reconnect. Confirm the other source is continuous and the missing source has a silent gap at the same time. Repeat while following a changed default and with a Bluetooth headset.
- Pause and speak, then resume. Confirm paused speech is excluded, markers seek correctly, and a native format change creates a readable new part.
- Terminate Orca during capture and reopen it. Verify the interrupted meeting is visible, recovered WAVs play, and the original bytes remain present. Exercise recovery on a separate test volume with limited free space.
- Record for at least two hours under transcription load. Check source alignment, split WAVs, disk warnings, and that installed tray controls and shortcuts work while the window is minimized.
