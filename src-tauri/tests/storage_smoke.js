/* global DESTINATION_JSON */
// Loaded only in the isolated WebView2 acceptance test.
window.addEventListener("DOMContentLoaded", async () => {
  const until = async (label, find) => {
    const deadline = Date.now() + 12000;
    while (Date.now() < deadline) {
      const result = find();
      if (result) return result;
      await new Promise(resolve => setTimeout(resolve, 100));
    }
    throw new Error(label + " timed out. " + document.body.innerText.slice(-1200));
  };
  const click = async name => {
    const button = await until(name, () => Array.from(document.querySelectorAll("button"))
      .find(element => element.textContent.trim() === name && !element.disabled));
    button.click();
  };
  const message = text => until(text, () => document.body.innerText.includes(text));
  try {
    await click("Storage Settings");
    await click("Pause");
    await click("Resume");
    await message("queue position 1");
    const input = await until("destination", () => document.querySelector('input[aria-label="Destination folder"]'));
    Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value").set.call(input, DESTINATION_JSON);
    input.dispatchEvent(new Event("input", { bubbles: true }));
    await click("Copy data");
    await message("Data copied and verified");
    await click("Check database");
    await message("Database integrity check passed");
    await click("Repair recordings");
    await message("No interrupted WAV files were recovered");
    await click("Build recovery copy");
    window.confirm = text => text.startsWith("Activate the reviewed recovery copy?");
    await click("Activate recovery copy");
    await message("Recovery copy activated");
    document.title = "P2:passed";
  } catch (error) {
    document.title = "P2:" + String(error);
  }
});
