# Quick phrases

Left-click a phrase above the terminal input to send it using the current Enter behavior. Your draft and attachments stay in the editor. Right-click to insert the text at the cursor. You can undo that insertion like any other edit.

On narrow terminals, click `[>>]` for the next page and `[<<]` to return to the first. The bar uses the separator row above the input and hides when there is too little height to show it. Mouse clicks require a terminal that forwards them to Jcode.

In `~/.jcode/config.toml` (or `$JCODE_HOME/config.toml`), add `quick_phrases` to the existing `[display]` section or create the section if needed. Each button shows its `label` and uses `text` as the prompt. Both fields are required strings.

```toml
[display]
quick_phrases = [
    { label = "提交", text = "提交改动" },
    { label = "检查", text = "运行测试" },
]
```

The list replaces all nine built-in phrases in the order shown. Set `quick_phrases = []` to hide the buttons. Remove the setting to restore the defaults.
