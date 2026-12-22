-- Language servers, formatters and linters. Orbit finds these programs on
-- PATH and never installs them; `orbit --health` (or :health) shows what is
-- missing and how to install it.
--
-- Override in init.lua, for example:
--   orbit.lsp.languages.python.servers = { { name = "pylsp", cmd = { "pylsp" } } }
--   orbit.formatters.py = nil            -- no formatter for Python
--   orbit.option.set("format_on_save", false)

orbit.lsp = orbit.lsp or {}

-- Per language: file extensions, project root markers, and servers to try
-- in order (the first one found on PATH is used).
orbit.lsp.languages = {
  rust = {
    extensions = { "rs" },
    roots = { "Cargo.toml" },
    servers = {
      { name = "rust-analyzer", cmd = { "rust-analyzer" },
        install = "rustup component add rust-analyzer" },
    },
  },
  python = {
    extensions = { "py", "pyi" },
    roots = { "pyproject.toml", "setup.py", "setup.cfg", "requirements.txt" },
    servers = {
      { name = "basedpyright", cmd = { "basedpyright-langserver", "--stdio" },
        install = "pip install basedpyright" },
      { name = "pyright", cmd = { "pyright-langserver", "--stdio" },
        install = "npm i -g pyright" },
    },
  },
  lua = {
    extensions = { "lua" },
    roots = { ".luarc.json", "stylua.toml" },
    servers = {
      { name = "lua-language-server", cmd = { "lua-language-server" },
        install = "brew install lua-language-server  (or your package manager)" },
    },
  },
  toml = {
    extensions = { "toml" },
    roots = {},
    servers = {
      { name = "taplo", cmd = { "taplo", "lsp", "stdio" }, install = "cargo install taplo-cli --locked" },
    },
  },
  json = {
    extensions = { "json" },
    roots = { "package.json" },
    servers = {
      { name = "vscode-json-language-server", cmd = { "vscode-json-language-server", "--stdio" },
        install = "npm i -g vscode-langservers-extracted" },
    },
  },
  markdown = {
    extensions = { "md", "markdown" },
    roots = {},
    servers = {
      { name = "marksman", cmd = { "marksman", "server" }, install = "brew install marksman" },
    },
  },
  go = {
    extensions = { "go" },
    roots = { "go.mod" },
    servers = {
      { name = "gopls", cmd = { "gopls" }, install = "go install golang.org/x/tools/gopls@latest" },
    },
  },
  typescript = {
    extensions = { "ts", "tsx", "js", "jsx", "mjs", "cjs" },
    roots = { "package.json", "tsconfig.json" },
    servers = {
      { name = "typescript-language-server", cmd = { "typescript-language-server", "--stdio" },
        install = "npm i -g typescript typescript-language-server" },
    },
  },
  c = {
    extensions = { "c", "h", "cc", "cpp", "hpp", "cxx" },
    roots = { "compile_commands.json", "CMakeLists.txt", "Makefile" },
    servers = {
      { name = "clangd", cmd = { "clangd" }, install = "brew install llvm  (or apt install clangd)" },
    },
  },
}

-- External formatters by file extension. The buffer goes in on stdin and
-- the result comes out on stdout; `%f` becomes the file's path. Used before
-- a language server's formatting when the program is found.
orbit.formatters = {
  rs = "rustfmt --edition 2021",
  py = "ruff format --stdin-filename %f -",
  go = "gofmt",
  lua = "stylua --stdin-filepath %f -",
  sh = "shfmt",
  js = "prettier --stdin-filepath %f",
  ts = "prettier --stdin-filepath %f",
  tsx = "prettier --stdin-filepath %f",
  jsx = "prettier --stdin-filepath %f",
  css = "prettier --stdin-filepath %f",
  md = "prettier --stdin-filepath %f",
  json = "prettier --stdin-filepath %f",
  toml = "taplo fmt -",
}

-- External linters by extension, run after each save. `pattern` is a regex
-- with named groups line, col (optional), severity (optional) and message;
-- the default reads `file:line:col: severity: message` (gcc style).
orbit.linters = {
  sh = { cmd = "shellcheck -f gcc %f" },
  bash = { cmd = "shellcheck -f gcc %f" },
}
