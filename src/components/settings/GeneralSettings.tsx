import { useEffect, useState } from "react";
import { getCloseToTray, setCloseToTray } from "../../api/recorder";

export default function GeneralSettings({ disabled }: { disabled: boolean }) {
  const [closeToTray, setCloseToTrayState] = useState<boolean | null>(null);
  const [error, setError] = useState<string | null>(null);

  useEffect(() => {
    let active = true;
    getCloseToTray()
      .then((value) => { if (active) setCloseToTrayState(value); })
      .catch((err: unknown) => { if (active) setError(err instanceof Error ? err.message : String(err)); });
    return () => { active = false; };
  }, []);

  const change = async (enabled: boolean) => {
    setError(null);
    try {
      await setCloseToTray(enabled);
      setCloseToTrayState(enabled);
    } catch (err) {
      setError(err instanceof Error ? err.message : String(err));
    }
  };

  return (
    <section aria-label="General settings">
      <h2>Window</h2>
      <label>
        <input
          type="checkbox"
          checked={closeToTray === true}
          disabled={disabled || closeToTray === null}
          onChange={(event) => void change(event.currentTarget.checked)}
        />
        {" "}Keep Orca running in the tray when the window is closed
      </label>
      <p>
        When off, closing the window quits Orca. A recording in progress always hides to the tray instead, so it is never lost.
      </p>
      {error && <p role="alert">{error}</p>}
    </section>
  );
}
