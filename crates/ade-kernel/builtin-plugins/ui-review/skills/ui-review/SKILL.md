---
name: ui-review
description: Review an interface, a page or a text that the user wants to improve, and hand in suggestions they can accept or ignore one by one. Use it when the user asks for a review, a critique or ideas for improvement, not when they ask you to change something right away.
---

# Review and suggest

The user decides about every suggestion in the review workbench of TOMO. You only look and suggest. Do not change the project in the same task.

1. Look at the real thing. Start the app or open the page, and take screenshots of the states that matter: narrow and wide, light and dark, empty and full. A review from the code alone misses what the user sees. If you cannot run it, say so in the reason.
   Work in the folder `artifacts` of your Bot folder, not in the project. Chrome, Edge and Chromium only take pictures inside the sandbox of TOMO with a profile of their own: `<browser> --headless=new --no-sandbox --disable-breakpad --disable-crash-reporter --user-data-dir=<work folder>/profile --hide-scrollbars --force-device-scale-factor=2 --window-size=1280,800 --screenshot=<file.png> <address>`. On macOS the program is `/Applications/Google Chrome.app/Contents/MacOS/Google Chrome`. Windows narrower than 500 pixels need an `iframe` of that width in a page of your own.
2. Pick what matters. Three to eight suggestions that a user of the product would notice are worth more than twenty details. Leave out matters of taste.
3. For each suggestion prepare:
   - `title`: the change in a few words, in the user's language.
   - `reason`: what is wrong now and for whom, in one or two sentences.
   - `where`: the page and the file, such as `Settings, src/Settings.tsx`.
   - a before and an after. For something visual, `before_image` is a screenshot. For `after_image`, change the page in your workspace, take the same picture, and undo the change. If that takes too long, describe the after in words in `after`. For a text, put the old and the new words into `before` and `after`.
   Before and after pictures need the same size and the same place on the page.
4. Hand them in with one call of `submit_review`. Name the files with their path.
5. Close with one or two sentences: how many suggestions there are and which one matters most. Do not repeat the list, because the user reads it in the workbench.

When you get a task that carries out accepted suggestions, do exactly these and nothing else, and hand over a picture of each result.
