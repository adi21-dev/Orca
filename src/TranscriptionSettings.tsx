import type { TranscriptionSettingsDto } from "./api/bindings/TranscriptionSettingsDto";
import type { ModelInfoDto } from "./api/bindings/ModelInfoDto";
import { useEffect, useState } from "react";
import { getAutomaticTranscription, setAutomaticTranscription, getAutoDiarize, setAutoDiarize, getIdlePluggedScheduling, setIdlePluggedScheduling, getLivePreviewEnabled, setLivePreviewEnabled, getTranscriptionSettings, setTranscriptionSettings, getDefaultFinalModel, listModels } from "./api/recorder";
import { choosePresetModel } from "./transcriptionPresetModel";

const MAX_VOCABULARY_TERMS = 200;
const MAX_TERM_LENGTH = 64;

function parseVocabulary(text: string): string[] {
  const terms = text.split("\n").map((line) => line.trim()).filter((line) => line.length > 0);
  if (terms.length > MAX_VOCABULARY_TERMS) throw new Error(`Use at most ${MAX_VOCABULARY_TERMS} vocabulary terms.`);
  if (terms.some((term) => [...term].length > MAX_TERM_LENGTH)) throw new Error(`Each vocabulary term must be ${MAX_TERM_LENGTH} characters or fewer.`);
  return terms;
}

export default function TranscriptionSettings() {
  const [preset, setPreset] = useState<TranscriptionSettingsDto["preset"]>("balanced");
  const [enabled, setEnabled] = useState<boolean | null>(null);
  const [autoDiarizeEnabled, setAutoDiarizeEnabled] = useState<boolean | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [saving, setSaving] = useState(false);
  const [idleOnly, setIdleOnly] = useState<boolean | null>(null);
  const [livePreview, setLivePreview] = useState<boolean | null>(null);
  const [punctuation, setPunctuation] = useState<boolean | null>(null);
  const [language, setLanguage] = useState("");
  const [vocabularyText, setVocabularyText] = useState("");
  const [modelLanguages, setModelLanguages] = useState<string[]>([]);
  const [installedModels, setInstalledModels] = useState<ModelInfoDto[] | null>(null);
  const [settingsError, setSettingsError] = useState<string | null>(null);
  const [settingsSaved, setSettingsSaved] = useState(false);

  useEffect(() => {
    let active = true;
    getAutomaticTranscription().then((value) => { if (active) setEnabled(value); })
      .catch((cause) => { if (active) setError(String(cause)); });
    getAutoDiarize().then((value) => { if (active) setAutoDiarizeEnabled(value); })
      .catch((cause) => { if (active) setError(String(cause)); });
    getIdlePluggedScheduling().then((value) => { if (active) setIdleOnly(value); })
      .catch((cause) => { if (active) setError(String(cause)); });
    getLivePreviewEnabled().then((value) => { if (active) setLivePreview(value); })
      .catch((cause) => { if (active) setError(String(cause)); });
    getTranscriptionSettings().then((value) => {
      if (!active) return;
      setPreset(value.preset);
      setPunctuation(value.punctuation);
      setLanguage(value.language ?? "");
      setVocabularyText(value.vocabulary.join("\n"));
    }).catch((cause) => { if (active) setSettingsError(String(cause)); });
    Promise.all([getDefaultFinalModel(), listModels()]).then(([modelId, models]) => {
      if (!active) return;
      const model = models.find((candidate) => candidate.id === modelId);
      setModelLanguages(model?.languages ?? []);
      setInstalledModels(models);
    }).catch(() => { if (active) { setModelLanguages([]); setInstalledModels(null); } });
    return () => { active = false; };
  }, []);

  const saveSettings = async () => {
    setSettingsSaved(false);
    let vocabulary: string[];
    try { vocabulary = parseVocabulary(vocabularyText); }
    catch (cause) { setSettingsError(cause instanceof Error ? cause.message : String(cause)); return; }
    setSaving(true);
    setSettingsError(null);
    try {
      await setTranscriptionSettings({ preset, punctuation: punctuation === true, language: language || null, vocabulary });
      setSettingsSaved(true);
    }
    catch (cause) { setSettingsError(String(cause)); }
    finally { setSaving(false); }
  };

  const update = async (value: boolean) => {
    setSaving(true);
    setError(null);
    try { await setAutomaticTranscription(value); setEnabled(value); }
    catch (cause) { setError(String(cause)); }
    finally { setSaving(false); }
  };

  const updateIdle = async (value: boolean) => {
    setSaving(true); setError(null);
    try { await setIdlePluggedScheduling(value); setIdleOnly(value); }
    catch (cause) { setError(String(cause)); }
    finally { setSaving(false); }
  };

  const updateAutoDiarize = async (value: boolean) => {
    setSaving(true); setError(null);
    try { await setAutoDiarize(value); setAutoDiarizeEnabled(value); }
    catch (cause) { setError(String(cause)); }
    finally { setSaving(false); }
  };

  const updateLivePreview = async (value: boolean) => {
    setSaving(true); setError(null);
    try { await setLivePreviewEnabled(value); setLivePreview(value); }
    catch (cause) { setError(String(cause)); }
    finally { setSaving(false); }
  };

  return <>
  <section className="orca-card" aria-label="Transcription scheduling">
    <h2>Transcription scheduling</h2>
    <label><input type="checkbox" checked={enabled === true} disabled={enabled === null || saving}
      onChange={(event) => void update(event.target.checked)} /> Automatically transcribe new recordings</label>
    <label><input type="checkbox" checked={autoDiarizeEnabled === true} disabled={autoDiarizeEnabled === null || saving}
      onChange={(event) => void updateAutoDiarize(event.target.checked)} /> Automatically identify speakers in new recordings</label>
    <label><input type="checkbox" checked={idleOnly === true} disabled={idleOnly === null || saving}
      onChange={(event) => void updateIdle(event.target.checked)} /> Start queued jobs only when plugged in and idle for five minutes</label>
    <p>Uses the first available speech model once one is installed. Jobs wait until recording finishes and battery is above 20% or plugged in.</p>
    <label><input type="checkbox" checked={livePreview === true} disabled={livePreview === null || saving}
      onChange={(event) => void updateLivePreview(event.target.checked)} /> Show live draft transcript while recording</label>
    <p>Draft text is never saved. Turning this off does not affect recording or the final transcript.</p>
    {error && <p role="alert">Unable to update transcription settings: {error}</p>}
  </section>
  <section className="orca-card" aria-label="Transcription options">
    <h2>Transcription options</h2>
    <label>Resource preset
      <select value={preset} disabled={saving || punctuation === null} onChange={(event) => {
        const value = event.target.value;
        if (value === "fast" || value === "balanced" || value === "accurate") {
          setPreset(value);
          setSettingsSaved(false);
        }
      }}>
        <option value="fast">Fast · 10 seconds of context · up to 6 CPU threads</option>
        <option value="balanced">Balanced · 20 seconds of context · up to 4 CPU threads</option>
        <option value="accurate">Accurate · 30 seconds of context · up to 6 CPU threads</option>
      </select>
    </label>
    <p>Context applies to final transcription. Live preview uses half the thread limit per source. Speed and accuracy depend on the selected model.</p>
    {installedModels && (() => {
      const choice = choosePresetModel(preset, installedModels);
      return choice.kind === "missing"
        ? <p role="status">{choice.message}</p>
        : <p role="status">This preset uses the {choice.model.name} speech model ({(choice.model.size_bytes / 1024 ** 2).toFixed(0)} MiB){choice.onlyModel ? ", the only one installed" : ""}. Automatic scheduling still uses your default final model.</p>;
    })()}
    <label><input type="checkbox" checked={punctuation === true} disabled={punctuation === null || saving}
      onChange={(event) => setPunctuation(event.target.checked)} /> Automatic punctuation</label>
    <label>Transcription language
      <select value={language} disabled={saving} onChange={(event) => setLanguage(event.target.value)}>
        <option value="">Auto-detect</option>
        {modelLanguages.map((code) => <option key={code} value={code}>{code}</option>)}
      </select>
    </label>
    <label>Custom vocabulary
      <textarea rows={5} value={vocabularyText} disabled={saving || punctuation === null}
        placeholder="One term per line" onChange={(event) => setVocabularyText(event.target.value)} />
    </label>
    <button type="button" disabled={saving || punctuation === null} onClick={() => void saveSettings()}>Save transcription settings</button>
    {settingsSaved && <p>Transcription settings saved.</p>}
    {settingsError && <p role="alert">Unable to save transcription settings: {settingsError}</p>}
  </section>
  </>;
}
