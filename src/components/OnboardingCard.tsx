import { useState } from "react";
import { IconClose } from "./Icons";

export const ONBOARDING_DISMISSED_KEY = "orca.onboardingDismissed";

export function readOnboardingDismissed(): boolean {
  try {
    return window.localStorage.getItem(ONBOARDING_DISMISSED_KEY) === "true";
  } catch {
    return false;
  }
}

function persistOnboardingDismissed() {
  try {
    window.localStorage.setItem(ONBOARDING_DISMISSED_KEY, "true");
  } catch {
    // Storage can be unavailable; the card then simply shows again next launch.
  }
}

const TIPS = [
  "Start a recording from the sidebar or with your recording shortcut. Shortcuts are set in Settings > Recording.",
  "Transcripts need a model. Install one in Settings > Transcription.",
  "Audio cleanup is off by default, and transcripts are never deleted automatically.",
  "Press ? at any time to see keyboard shortcuts.",
];

export default function OnboardingCard() {
  const [dismissed, setDismissed] = useState(readOnboardingDismissed);
  if (dismissed) return null;

  const dismiss = () => {
    persistOnboardingDismissed();
    setDismissed(true);
  };

  return (
    <section className="orca-card orca-onboarding" aria-label="Welcome to Orca">
      <div className="orca-card-header">
        <h2>Welcome to Orca</h2>
        <button type="button" className="orca-btn orca-btn-sm orca-btn-icon" onClick={dismiss} aria-label="Skip welcome tips">
          <IconClose size={14} />
        </button>
      </div>
      <ul>
        {TIPS.map((tip) => <li key={tip}>{tip}</li>)}
      </ul>
      <button type="button" className="orca-btn orca-btn-sm" onClick={dismiss}>Got it</button>
    </section>
  );
}
