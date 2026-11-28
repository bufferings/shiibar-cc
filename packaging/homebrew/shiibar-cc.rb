# Cask template for the bufferings/homebrew-tap release of Shiibar CC.
#
# This file is a template, not a valid cask: the version and sha256 values
# below are double-braced placeholders (VERSION and SHA256) that
# .github/workflows/bump-cask.yml substitutes when it renders
# this file into Casks/shiibar-cc.rb in the bufferings/homebrew-tap repository
# on every published (non-prerelease) GitHub Release. The lowercase
# `{{appdir}}` in `postflight_steps` is not one of them: it is a Homebrew
# install-step template token, left as is by the render and expanded by
# Homebrew when the step runs. ci.yml renders it with
# dummy values and runs `brew style` on the result so a syntax error
# here fails CI instead of surfacing only at bump time.
#
# arm64-only: there is no Intel build (no Intel Mac or CI runner to verify one
# on), so this cask intentionally omits an Intel/x86_64 variant rather than
# promising support that has never been tested. A source build from the
# repository is the alternative for Intel Macs.
cask "shiibar-cc" do
  version "{{VERSION}}"
  sha256 "{{SHA256}}"

  url "https://github.com/bufferings/shiibar-cc/releases/download/v#{version}/shiibar-cc-#{version}-arm64.zip"
  name "Shiibar CC"
  desc "Menu bar Claude Code tracker that jumps to its iTerm2, Terminal or Ghostty tab"
  homepage "https://github.com/bufferings/shiibar-cc"

  depends_on arch:  :arm64
  depends_on macos: :sonoma

  app "Shiibar CC.app"
  binary "#{appdir}/Shiibar CC.app/Contents/Helpers/shiibar-cc"
  binary "#{appdir}/Shiibar CC.app/Contents/Helpers/shiibar-ccd"
  binary "#{appdir}/Shiibar CC.app/Contents/Helpers/shiibar-cc-hook"

  # `postflight_steps`, not `postflight`: Homebrew 7 deprecated the plain
  # Ruby `*flight` blocks in favour of declarative `*_steps` blocks
  # (Library/Homebrew/cask/dsl.rb, "Calling `postflight` is deprecated!
  # Use `postflight_steps` instead."). Steps run inside Homebrew's cask
  # sandbox (Library/Homebrew/cask/artifact/install_steps.rb), which shapes
  # this step in four ways, all verified on-device with a throwaway cask
  # on Homebrew 7.0.10:
  # - The sandbox denies reads under the home directory, and names
  #   ~/.claude and ~/.claude.json explicitly (`deny_read_home` in
  #   Library/Homebrew/sandbox.rb). `writable_paths` re-allows reading and
  #   writing both, which is all the plugin commands touch there.
  # - HOME is replaced with a temporary directory, so the script restores
  #   the real home first; otherwise it would look for settings.json (and
  #   `claude` would look for its config) in the wrong place.
  # - ~/.gitconfig is on the same denied list, and git aborts when it
  #   cannot read it, which fails the marketplace clone. The script sets
  #   GIT_CONFIG_GLOBAL=/dev/null so git skips the user's global config;
  #   the clone is a public HTTPS repository and needs none.
  # - Network access is blocked unless `network_access: true`, and the
  #   marketplace commands clone from GitHub.
  postflight_steps do
    # Best-effort install/update of the hooks plugin: run the bundled
    # `shiibar-cc setup` (DESIGN.md §4.4), which holds the whole logic —
    # resolving `claude` (PATH, then ~/.local/bin/claude, since this step
    # runs outside the user's login shell), and the three-way branch on the
    # plugin's `enabledPlugins` entry (install / update / leave a disabled
    # plugin alone). Calling the CLI keeps that logic in one place for the
    # cask, source builds, and manual runs. The bundled binary is called by
    # its path inside the app, not through the `binary` symlink, so the step
    # does not depend on Homebrew's bin being on PATH. `{{appdir}}` is the
    # install-step template token for the directory `app` installs into
    # (Library/Homebrew/install_steps.rb, `expand_template_tokens`, which
    # expands tokens in `run` arguments). Ruby's `#{appdir}` does not work
    # here: the block is evaluated by `Homebrew::InstallSteps::DSL.build`,
    # which has no `appdir` method (checked by reading Homebrew 7.0.16's source, 2026-11-29).
    # Every failure is non-fatal for the cask install or upgrade (the caveats
    # below spell out the manual fallback): `claude` may not be installed,
    # the plugin commands may error, etc. `|| true` and
    # `must_succeed: false` keep the script's exit status non-fatal.
    run "/bin/bash",
        args:           ["-c", <<~SH],
          # Restore the real home directory (see the sandbox notes above).
          # Tilde expansion of the user name reads the home directory from the
          # user database, not from the overridden HOME.
          HOME="$(eval echo "~$(id -un)")"
          export HOME
          export GIT_CONFIG_GLOBAL=/dev/null

          "{{appdir}}/Shiibar CC.app/Contents/Helpers/shiibar-cc" setup || true
        SH
        must_succeed:   false,
        network_access: true,
        writable_paths: ["~/.claude", "~/.claude.json"]
  end

  # Insurance for `uninstall quit:` below: that Apple Event only reaches the
  # daemon while the app is running and still holds its socket. A daemon
  # whose socket file was already gone (app crash, a dropped handoff during
  # an install switch) is unreachable that way and would otherwise survive
  # `brew uninstall` as an orphan (DESIGN.md §8.8 / §4.2).
  #
  # `signal:` cannot do this instead: per the Homebrew Cask Cookbook
  # (https://docs.brew.sh/Cask-Cookbook#uninstall-signal), its targets are
  # bundle IDs, and shiibar-ccd is a bare helper binary with no bundle ID of
  # its own. `uninstall script:` (same page,
  # https://docs.brew.sh/Cask-Cookbook#uninstall-script) needs an existing
  # script file (`executable:`) rather than an inline command, so this uses
  # `uninstall_postflight_steps`, which runs after the uninstall artifacts
  # are processed (the steps form of "Stanza: *flight" on the same page; see
  # `postflight_steps` above for why steps). (`Cask/StanzaOrder` in
  # `brew style` requires this block to appear before `uninstall` in
  # the file.)
  #
  # Same pattern and `-xf` reasoning as scripts/dev-uninstall.sh: verified
  # on-device that `-xf` requires an exact match of the full argument list,
  # so a bare full-path invocation with no arguments matches while a
  # process that merely takes this path as an argument (e.g. `tail -f` on
  # it) does not. The daemon is always launched with the bundled absolute
  # path and no arguments (DaemonLifecycleManager.swift: `process.arguments
  # = []`). The `terminate_process` step is not used: its `match: :full`
  # runs `pkill -f` without `-x` (Library/Homebrew/install_steps.rb
  # `run_terminate_process`), which would also kill such a `tail -f`.
  # Verified on-device with a throwaway cask that `pkill` inside the cask
  # sandbox still signals the daemon. `must_succeed: false` because `pkill`
  # exits 1 when no daemon is running, the common case.
  uninstall_postflight_steps do
    run "/usr/bin/pkill",
        args:         ["-xf", "/.*/Shiibar CC\\.app/Contents/Helpers/shiibar-ccd"],
        must_succeed: false
  end

  uninstall quit: "cc.shiibar.menubar"

  zap trash: [
    "~/.local/state/shiibar-cc",
    "~/Library/Preferences/cc.shiibar.menubar.plist",
    "~/Library/Saved Application State/cc.shiibar.menubar.savedState",
  ]

  caveats do
    <<~EOS
      Shiibar CC tried to install its Claude Code hooks plugin automatically
      (skipped if it was already installed, disabled, or removed; skipped if
      the claude CLI wasn't found). While the plugin stays enabled, every
      brew upgrade of this cask also updates the hooks to match the app
      (running Claude Code sessions pick that up on their next restart).
      To install or update the plugin yourself, or if the automatic install
      didn't work:

        shiibar-cc setup

      Open Shiibar CC once to grant the notification permission it needs
      (it registers itself as a Login Item on that first launch too). It
      asks for the Automation permission of iTerm2, Terminal.app or Ghostty
      only when it first needs to control that terminal. Then verify
      everything end to end from the Setup Check tab of the ⌄ menu's
      Settings…, or from a terminal:

        shiibar-cc doctor

      To remove the hooks plugin: claude plugin uninstall shiibar-cc

      The notification permission has no removal command — revoke it
      yourself from System Settings > Notifications > Shiibar CC.
    EOS
  end
end
