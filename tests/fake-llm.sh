#!/bin/sh
# Stand-in for an LLM CLI: answers digest prompts with JSON and consolidation prompts with
# Markdown that keeps every bullet of the current file and the new learnings.
in=$(cat)
case "$in" in
  *"<transcript>"*)
    case "$in" in
      *"many facts"*)
        # More learnings than a topic file keeps, so some must go to the archive.
        items=""
        i=1
        while [ $i -le 45 ]; do
          items="$items{\"topic\":\"acme-app\",\"kind\":\"fact\",\"text\":\"Fact number $i holds.\"},"
          i=$((i + 1))
        done
        echo "{\"title\":\"Many facts\",\"summary\":\"Wrote down many facts.\",\"category\":\"software\",\"learnings\":[${items%,}]}" ;;
      *printer*) echo 'Here you go: {"title":"Printer","summary":"Fixed printer dropouts.","category":"hardware","skip":false,"learnings":[{"topic":"hardware","kind":"gotcha","text":"Power saving drops the printer off the wifi."}]}' ;;
      *"one more thing"*) echo '{"title":"Drag fix","summary":"Fixed drag, then docs.","category":"software","learnings":[{"topic":"acme-app","kind":"fact","text":"Docs live in docs/guide.md."}]}' ;;
      *) echo '{"title":"Drag fix","summary":"Fixed drag.","category":"software","learnings":[{"topic":"acme-app","kind":"fact","text":"Frames snap to the grid."},{"topic":"user","kind":"preference","text":"Run the linter before every commit. password=supersecret1"}]}' ;;
    esac ;;
  *)
    echo '```markdown'
    echo '## Summary'
    echo 'Merged memory. Second sentence.'
    echo
    echo '## Facts'
    printf '%s\n' "$in" | sed -n '/<current_file>/,/<\/current_file>/p' | grep '^- '
    printf '%s\n' "$in" | sed -n '/<new_learnings>/,/<\/new_learnings>/p' | grep '^- '
    echo '```' ;;
esac
