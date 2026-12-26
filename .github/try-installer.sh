#!/usr/bin/env bash
# Makes the poly-synth's installer, runs it on this machine and loads what it
# installed. For CI machines: it installs system-wide.
set -euo pipefail
name="Ichos Poly Synth"
cargo run -p cargo-ichos -- ichos installer poly-synth --format clap,vst3
inspect() { cargo run -p ichos-host --example inspect -- "$1"; }

if [ "$(uname)" = Darwin ]; then
    sudo installer -pkg target/bundled/"$name "*.pkg -target /
    folder="/Library/Audio/Plug-Ins"
    test -d "$folder/CLAP/$name.clap"
    inspect "$folder/VST3/$name.vst3"
    exit
fi

# Git Bash would turn /VERYSILENT into a path
export MSYS_NO_PATHCONV=1
folder="$(cygpath -u "$COMMONPROGRAMFILES")"
setup=(target/bundled/"$name "*" Setup.exe")
# an old version's file, which the new one doesn't have
mkdir -p "$folder/VST3/$name.vst3"
touch "$folder/VST3/$name.vst3/old"
"${setup[0]}" /VERYSILENT /SUPPRESSMSGBOXES /NORESTART /LOG=setup.log || { cat setup.log; exit 1; }
test -f "$folder/CLAP/$name.clap"
test ! -e "$folder/VST3/$name.vst3/old"
inspect "$(cygpath -w "$folder/VST3/$name.vst3")"

uninstall=("$(cygpath -u "$PROGRAMFILES")"/*/"$name"/unins000.exe)
"${uninstall[0]}" /VERYSILENT /SUPPRESSMSGBOXES /NORESTART
# it finishes in a copy of itself
for _ in $(seq 60); do
    [ -e "$folder/CLAP/$name.clap" ] || [ -e "$folder/VST3/$name.vst3" ] || exit 0
    sleep 1
done
echo "the uninstaller left the plugins behind" >&2
exit 1
