# Working on Umbercast

Bug reports, ideas and code are welcome. For something large, open an issue first, so that nobody works for nothing.

1. Run `build.bat` once, or `./build.sh` on Linux and on a Mac. It says what is missing.
2. Read [docs/DESIGN.md](docs/DESIGN.md) for how the parts fit together, and [docs/PLAN.md](docs/PLAN.md) for what is planned
   and what is left out on purpose.
3. Before you send a change, run both of these. They have to pass without a warning:

   ```powershell
   cargo clippy --workspace --all-targets
   ```
   ```powershell
   cargo test --workspace
   ```

   On Linux it is `cargo clippy --all-targets` and `tools/world.sh cargo test`: the first word gives the tests a display, a
   sound server and a keyring of their own. On a Mac it is `cargo clippy --all-targets` and `cargo test`.

   The tests need a graphics card. They never touch your own settings, stream anywhere, or open your webcam.

What matters here:

- **Write it yourself.** Nothing is copied from OBS Studio or another program, whatever its licence says.
- **Everything unsafe is in `crates/win` and `crates/camera`.** The other crates do without.
- **Keys and log-ins** are never written to a log, an error message or a test. Tests stream to this computer only.
- **Small changes** are read sooner than large ones, and a test that fails without your change says more than a long text.
- What users notice goes into [CHANGELOG.md](CHANGELOG.md): Umbercast shows it to them when it offers the new version.
- If you add a dependency, run `py tools/third-party.py`: it collects the licences.

What you send is published under the [GNU General Public License, version 3](LICENSE).
