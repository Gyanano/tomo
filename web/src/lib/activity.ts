/** What a running turn does right now, in the words that its engine gives. */
export function stepOf(line: string): string {
  const match = /^\[(assistant|tool|cmd)\]\s*(.*)$/.exec(line.trim());
  if (!match) return "";
  return match[1] === "assistant" ? match[2].replace(/[*`#>]/g, "").trim() : match[2];
}
