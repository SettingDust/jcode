# Search API engines

In your private `~/.jcode/config.toml`:

```toml
[websearch]
prefer_native = false
engine = "exa"
fallback_engines = []
# exa_api_key_env = "MY_EXA_TOKEN"
# exa_api_key = "replace-with-private-key"
```

| Engine | Default environment variable | Inline setting |
| --- | --- | --- |
| `firecrawl` | `FIRECRAWL_API_KEY` | `firecrawl_api_key` |
| `exa` | `EXA_API_KEY` | `exa_api_key` |
| `tavily` | `TAVILY_API_KEY` | `tavily_api_key` |
| `tinyfish` (TinySearch) | `TINYFISH_API_KEY` | `tinyfish_api_key` |

Set `<engine>_api_key_env` to change the variable name. A nonblank inline key takes precedence. Prefer environment variables: inline keys are plaintext on disk and are omitted when serializing the configuration. Never commit them.

Each request can incur charges. Empty results or failures can send the same query to fallback engines (default Bing). Use `[]` to disable fallback. TinySearch returns at most the first page.
