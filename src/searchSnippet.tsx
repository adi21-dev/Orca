import { Fragment } from "react";

/** Renders a backend snippet whose matches are wrapped in \u0001 and \u0002 markers. */
export function renderSnippet(snippet: string) {
  const pieces: { text: string; start: number; highlighted: boolean }[] = [];
  let cursor = 0;
  while (cursor < snippet.length) {
    const start = snippet.indexOf("\u0001", cursor);
    if (start < 0) {
      pieces.push({ text: snippet.slice(cursor), start: cursor, highlighted: false });
      break;
    }
    if (start > cursor) pieces.push({ text: snippet.slice(cursor, start), start: cursor, highlighted: false });
    const end = snippet.indexOf("\u0002", start + 1);
    if (end < 0) {
      pieces.push({ text: snippet.slice(start + 1), start, highlighted: true });
      break;
    }
    pieces.push({ text: snippet.slice(start + 1, end), start, highlighted: true });
    cursor = end + 1;
  }
  return (
    <>
      {pieces.map((piece) => piece.highlighted
        ? <mark key={piece.start}>{piece.text}</mark>
        : <Fragment key={piece.start}>{piece.text}</Fragment>)}
    </>
  );
}
