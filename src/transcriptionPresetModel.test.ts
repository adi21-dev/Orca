import { describe, expect, it } from "vitest";
import type { ModelInfoDto } from "./api/bindings/ModelInfoDto";
import { choosePresetModel } from "./transcriptionPresetModel";

function model(id: string, sizeBytes: number, roles = ["asr"]): ModelInfoDto {
  return {
    id, name: id, file_name: `${id}.gguf`, size_bytes: sizeBytes, roles, max_speakers: null,
    capabilities_verified: true, languages: [], supports_streaming: false,
  };
}

describe("choosePresetModel", () => {
  const models = [model("large", 900), model("vad", 1, ["vad"]), model("small", 100), model("medium", 400)];

  it("maps Fast, Balanced, and Accurate to the smallest, middle, and largest installed speech model", () => {
    expect(choosePresetModel("fast", models)).toMatchObject({ kind: "installed", model: { id: "small" }, onlyModel: false });
    expect(choosePresetModel("balanced", models)).toMatchObject({ kind: "installed", model: { id: "medium" } });
    expect(choosePresetModel("accurate", models)).toMatchObject({ kind: "installed", model: { id: "large" } });
  });

  it("uses the only installed speech model for every preset and says so", () => {
    expect(choosePresetModel("accurate", [model("only", 10)])).toMatchObject({ kind: "installed", onlyModel: true });
  });

  it("says which model is needed when no speech model is installed", () => {
    const choice = choosePresetModel("fast", [model("vad", 1, ["vad"])]);
    expect(choice.kind).toBe("missing");
    if (choice.kind === "missing") expect(choice.message).toContain("No speech model is installed");
  });
});
