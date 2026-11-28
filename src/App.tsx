
import { useState, useEffect } from "react";
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";

interface TranscriptEvent {
  time_ms: number;
  source: string;
  speaker: string;
  text: string;
}

function App() {
  const [isRecording, setIsRecording] = useState(false);
  const [isBusy, setIsBusy] = useState(false);
  const [transcripts, setTranscripts] = useState<TranscriptEvent[]>([]);
  const [error, setError] = useState<string | null>(null);

  // Listen for live transcription events.
  useEffect(() => {
    let unlisten: (() => void) | undefined;
    let cancelled = false;

    listen<TranscriptEvent>("transcript", (event) => {
      setTranscripts((prev) => [...prev, event.payload]);
    })
      .then((stopListening) => {
        if (cancelled) {
          stopListening();
        } else {
          unlisten = stopListening;
        }
      })
      .catch((err) => {
        setError(`Failed to listen for transcripts: ${String(err)}`);
      });

    return () => {
      cancelled = true;
      unlisten?.();
    };
  }, []);

  // Start or stop recording.
  const handleToggleRecording = async () => {
    if (isBusy) return;

    setIsBusy(true);
    setError(null);

    try {
      if (isRecording) {
        await invoke<string>("stop_recording");
        setIsRecording(false);
      } else {
        setTranscripts([]);

        await invoke<string>("start_recording");

        setIsRecording(true);
      }
    } catch (err) {
      setError(String(err));
    } finally {
      setIsBusy(false);
    }
  };

  // Format milliseconds as MM:SS.
  const formatTime = (timeMs: number) => {
    const totalSeconds = Math.floor(timeMs / 1000);
    const minutes = Math.floor(totalSeconds / 60);
    const seconds = totalSeconds % 60;

    return `${String(minutes).padStart(2, "0")}:${String(seconds).padStart(2, "0")}`;
  };

  return (
    <div
      style={{
        padding: "20px",
        fontFamily: "sans-serif",
        maxWidth: "800px",
        margin: "0 auto",
      }}
    >
      <h1>Orca</h1>

      <button
        onClick={handleToggleRecording}
        disabled={isBusy}
        style={{
          padding: "10px 20px",
          fontSize: "16px",
          backgroundColor: isRecording ? "#e53e3e" : "#38a169",
          color: "white",
          border: "none",
          borderRadius: "5px",
          cursor: isBusy ? "not-allowed" : "pointer",
          opacity: isBusy ? 0.6 : 1,
          marginBottom: "20px",
        }}
      >
        {isBusy
          ? "Please wait..."
          : isRecording
            ? "⏹ Stop Recording"
            : "🎙️ Start Recording"}
      </button>

      <div style={{ marginBottom: "15px" }}>
        <strong>Status: </strong>
        <span style={{ color: isRecording ? "#38a169" : "#718096" }}>
          {isRecording ? "Recording" : "Stopped"}
        </span>
      </div>

      {error && (
        <div
          style={{
            padding: "12px",
            marginBottom: "15px",
            backgroundColor: "#fed7d7",
            color: "#9b2c2c",
            borderRadius: "5px",
          }}
        >
          {error}
        </div>
      )}

      <div
        style={{
          border: "1px solid #ccc",
          padding: "15px",
          height: "400px",
          overflowY: "auto",
          borderRadius: "5px",
          backgroundColor: "#f9f9f9",
        }}
      >
        {transcripts.length === 0 ? (
          <p style={{ color: "#888" }}>
            Transcript will appear here...
          </p>
        ) : (
          transcripts.map((t, i) => (
            <div key={i} style={{ marginBottom: "12px" }}>
              <strong
                style={{
                  color:
                    t.source === "microphone" ? "#2b6cb0" : "#d69e2e",
                }}
              >
                [{formatTime(t.time_ms)}] {t.speaker} ({t.source}):
              </strong>

              <span style={{ marginLeft: "8px" }}>
                {t.text}
              </span>
            </div>
          ))
        )}
      </div>

      <p style={{ color: "#718096", fontSize: "13px" }}>
        Total transcription segments: {transcripts.length}
      </p>
    </div>
  );
}

export default App;
