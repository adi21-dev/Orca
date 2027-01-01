import type { ModelInfoDto } from "./api/bindings/ModelInfoDto";

export type TranscriptionPreset = "fast" | "balanced" | "accurate";

export type PresetModelChoice =
  | { kind: "installed"; model: ModelInfoDto; onlyModel: boolean }
  | { kind: "missing"; message: string };

// Models carry no speed tier, so presets rank installed speech models by file size:
// Fast takes the smallest, Accurate the largest, Balanced the middle one.
export function speechModels(models: ModelInfoDto[]): ModelInfoDto[] {
  return models
    .filter((model) => model.roles.includes("asr"))
    .sort((a, b) => a.size_bytes - b.size_bytes || a.id.localeCompare(b.id));
}

export function choosePresetModel(preset: TranscriptionPreset, models: ModelInfoDto[]): PresetModelChoice {
  const speech = speechModels(models);
  if (speech.length === 0) {
    return {
      kind: "missing",
      message: "No speech model is installed. Install a GGUF speech model to use this preset: Fast works with a small model, Accurate needs a large one.",
    };
  }
  const index = preset === "fast" ? 0 : preset === "accurate" ? speech.length - 1 : Math.round((speech.length - 1) / 2);
  return { kind: "installed", model: speech[index], onlyModel: speech.length === 1 };
}
