#!/usr/bin/env nu
#MISE description="Install, lock, and verify a verctl release with mise"
# allow-nested-mise: fixture probe installs and executes the release in an empty directory.
#
# VERSION is the release version.
# PLATFORMS is the comma-separated mise platforms of every declared target.
# TARGET_ARCH is the runner's architecture (x64 or arm64).
# LIBC is gnu, musl, or none (macOS).

const TOOL = "packslip:github.com/victor-software-house/verctl"
const ALPINE_IMAGE = "alpine:3.24"

def host-arch [] {
  match (^uname -m | str trim) {
    "x86_64" | "amd64" => "x64",
    "arm64" | "aarch64" => "arm64",
    $other => $other,
  }
}

def check-lockfile [lock_path: path, platforms: list<string>] {
  let raw = (open --raw $lock_path)
  for platform in $platforms {
    let marker = $"\"platforms.($platform)\"]"
    if not ($raw | str contains $marker) {
      error make --unspanned { msg: $"✘ mise.lock lists no ($platform) entry" }
    }
  }
}

def check-elf [binary: path, libc: string] {
  if $libc == "none" {
    return "none"
  }
  let line = (
    ^readelf -lW $binary
    | lines
    | where {|l| $l | str contains "Requesting program interpreter:" }
    | get 0?
    | default ""
  )
  let interpreter = if ($line | is-empty) {
    ""
  } else {
    $line | parse --regex 'Requesting program interpreter: (?<interp>.*)\]' | first | get interp
  }
  let ok = match $libc {
    "gnu" => ($interpreter | str contains "/ld-linux"),
    "musl" => (($interpreter | is-empty) or ($interpreter | str contains "/ld-musl")),
    _ => false,
  }
  if not $ok {
    error make --unspanned {
      msg: $"✘ host needs ($libc), and installed binary interpreter is '($interpreter)'"
    }
  }
  $interpreter
}

def check-bundled-files [install_dir: path, live_spec: string, live_skill: string] {
  let spec_path = ($install_dir | path join "share/usage/ver.kdl")
  let skill_path = ($install_dir | path join "share/skills/verctl/SKILL.md")
  if not ($spec_path | path exists) {
    error make --unspanned { msg: $"✘ installed tree has no ($spec_path)" }
  }
  if not ($skill_path | path exists) {
    error make --unspanned { msg: $"✘ installed tree has no ($skill_path)" }
  }
  if (open --raw $spec_path | str trim) != ($live_spec | str trim) {
    error make --unspanned { msg: $"✘ ($spec_path) differs from `ver --usage-spec`" }
  }
  if (open --raw $skill_path | str trim) != ($live_skill | str trim) {
    error make --unspanned { msg: $"✘ ($skill_path) differs from `ver skill`" }
  }
}

def verify-native [version: string, platforms: list<string>, libc: string] {
  let base = (
    $env.CONSUMER_DIR?
    | default ($env.RUNNER_TEMP? | default ($env.TMPDIR? | default "/tmp"))
  )
  let project = ($base | path join "consumer")
  rm -rf $project
  mkdir $project

  do {
    cd $project
    ^mise use $"($TOOL)@($version)"
    with-env { MISE_LOCKFILE: "1" } {
      ^mise lock --platform ($platforms | str join ",")
    }
    check-lockfile ($project | path join "mise.lock") $platforms

    let binary = (^mise which ver | str trim)
    let printed_version = (^$binary --version | str trim)
    if not ($printed_version | str contains $version) {
      error make --unspanned {
        msg: $"✘ ver --version printed '($printed_version)', not ($version)"
      }
    }

    let interpreter = (check-elf $binary $libc)
    let skills = (^mise skills ls | lines)
    if not ($skills | any {|l| $l | str starts-with "verctl " }) {
      error make --unspanned { msg: "✘ mise skills ls lists no verctl skill" }
    }

    let install_dir = (^mise where $TOOL | str trim)
    let live_spec = (^$binary --usage-spec)
    let live_skill = (^$binary skill)
    check-bundled-files $install_dir $live_spec $live_skill

    {
      mode: "native",
      version: $printed_version,
      platforms: $platforms,
      libc: $libc,
      interpreter: $interpreter,
      usage_spec: "share/usage/ver.kdl",
      skill: "share/skills/verctl/SKILL.md",
    }
  }
}

def docker-run [work: path, uid_gid: string, extra_env: list<string>, cmd: list<string>] {
  let args = (
    [
      "run" "--rm"
      "-u" $uid_gid
      "-v" $"($work):/work"
      "-w" "/work/project"
      "-e" "HOME=/work/home"
      "-e" "MISE_DATA_DIR=/work/data"
      "-e" "MISE_CONFIG_DIR=/work/config"
      "-e" "MISE_CACHE_DIR=/work/cache"
      "-e" "MISE_STATE_DIR=/work/state"
      "-e" "GITHUB_TOKEN"
    ]
    | append $extra_env
    | append [$ALPINE_IMAGE]
    | append $cmd
  )
  ^docker ...$args
}

def verify-musl [version: string, platforms: list<string>, arch: string] {
  let mise_version = (open mise.toml | get min_version)
  let asset = $"mise-v($mise_version)-linux-($arch)-musl.tar.gz"
  let base_url = $"https://github.com/jdx/mise/releases/download/v($mise_version)"
  let uid_gid = $"((^id -u | str trim)):((^id -g | str trim))"
  let work = (^mktemp -d | str trim)
  try {
    for sub in ["mise" "project" "home" "data" "config" "cache" "state"] {
      mkdir ($work | path join $sub)
    }
    let tarball = ($work | path join $asset)
    let sums_path = ($work | path join "SHASUMS256.txt")
    ^curl -fsSL -o $tarball $"($base_url)/($asset)"
    ^curl -fsSL -o $sums_path $"($base_url)/SHASUMS256.txt"
    let expected_sha = (
      open --raw $sums_path
      | lines
      | where {|l| $l | str ends-with $"  ./($asset)" }
      | first
      | split row " "
      | first
    )
    let actual_sha = (open --raw $tarball | hash sha256)
    if $actual_sha != $expected_sha {
      error make --unspanned {
        msg: $"✘ ($asset) SHA-256 mismatch: expected ($expected_sha), got ($actual_sha)"
      }
    }
    ^tar -xzf $tarball -C ($work | path join "mise") --strip-components=1

    docker-run $work $uid_gid [] ["/work/mise/bin/mise" "use" $"($TOOL)@($version)"]
    docker-run $work $uid_gid ["-e" "MISE_LOCKFILE=1"] [
      "/work/mise/bin/mise" "lock" "--platform" ($platforms | str join ",")
    ]
    check-lockfile ($work | path join "project/mise.lock") $platforms

    let binary_in_container = (
      docker-run $work $uid_gid [] ["/work/mise/bin/mise" "which" "ver"] | str trim
    )
    let printed_version = (
      docker-run $work $uid_gid [] [$binary_in_container "--version"] | str trim
    )
    if not ($printed_version | str contains $version) {
      error make --unspanned {
        msg: $"✘ ver --version printed '($printed_version)', not ($version)"
      }
    }

    let install_in_container = (
      docker-run $work $uid_gid [] ["/work/mise/bin/mise" "where" $TOOL] | str trim
    )
    let host_install = ($install_in_container | str replace "/work" $work)
    let resolved_in_container = (
      docker-run $work $uid_gid [] ["readlink" "-f" $binary_in_container] | str trim
    )
    let host_binary = ($resolved_in_container | str replace "/work" $work)
    let interpreter = (check-elf $host_binary "musl")

    let skills = (
      docker-run $work $uid_gid [] ["/work/mise/bin/mise" "skills" "ls"] | lines
    )
    if not ($skills | any {|l| $l | str starts-with "verctl " }) {
      error make --unspanned { msg: "✘ mise skills ls lists no verctl skill" }
    }

    let live_spec = (docker-run $work $uid_gid [] [$binary_in_container "--usage-spec"])
    let live_skill = (docker-run $work $uid_gid [] [$binary_in_container "skill"])
    check-bundled-files $host_install $live_spec $live_skill

    let result = {
      mode: "alpine-musl",
      version: $printed_version,
      platforms: $platforms,
      libc: "musl",
      interpreter: $interpreter,
      usage_spec: "share/usage/ver.kdl",
      skill: "share/skills/verctl/SKILL.md",
    }
    rm -rf $work
    $result
  } catch {|err|
    rm -rf $work
    error make --unspanned { msg: $err.msg }
  }
}

def main [] {
  let host = (host-arch)
  let target_arch = $env.TARGET_ARCH
  if $host != $target_arch {
    error make --unspanned { msg: $"✘ runner is ($host) and target is ($target_arch)" }
  }
  let version = $env.VERSION
  let platforms = ($env.PLATFORMS | split row "," | where {|p| $p | is-not-empty })
  let libc = $env.LIBC

  let report = if $libc == "musl" {
    verify-musl $version $platforms $target_arch
  } else {
    verify-native $version $platforms $libc
  }
  print ($report | to json)
}
