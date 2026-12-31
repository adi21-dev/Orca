export function selectedSpeech(card: HTMLElement | null, format: (text: string, index: number) => string = (text) => text) {
  const selection = window.getSelection();
  if (!selection?.rangeCount || selection.isCollapsed) return "";
  const range = selection.getRangeAt(0);
  const body = card?.querySelector(".orca-transcript-body");
  if (!body?.contains(range.commonAncestorContainer)) return "";
  const parts: string[] = [];
  const rows = body.querySelectorAll(".orca-segment");
  const lines = rows.length ? rows : body.querySelectorAll(".orca-segment-text");
  lines.forEach((row, index) => {
    const line = rows.length ? row.querySelector(".orca-segment-text") : row;
    if (!line) return;
    if (!range.intersectsNode(line)) return;
    const part = document.createRange();
    part.selectNodeContents(line);
    if (line.contains(range.startContainer)) part.setStart(range.startContainer, range.startOffset);
    if (line.contains(range.endContainer)) part.setEnd(range.endContainer, range.endOffset);
    if (part.toString().trim()) parts.push(format(part.toString(), index));
  });
  return parts.join("\n");
}
