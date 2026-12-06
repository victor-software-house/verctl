#!/usr/bin/env nu
#MISE description="Plan one consumer job per target the release declares"
# The released verctl reads the asset plan of the release's own .config/ver.toml.
# A musl target runs on its native Linux runner and probes inside Alpine via Docker.
#
# VERSION is the release version, and RELEASE_DIR is a checkout of its tag.

const TOOL = "packslip:github.com/victor-software-house/verctl"

def mise-platform [target: record] {
  let os = if $target.os == "darwin" { "macos" } else { $target.os }
  let suffix = if ($target.triple | str ends-with "-musl") { "-musl" } else { "" }
  $"($os)-($target.arch)($suffix)"
}

def main [] {
  let version = $env.VERSION
  let release_dir = $env.RELEASE_DIR
  let project = (^mktemp -d | str trim)
  try {
    do {
      cd $project
      ^mise use $"($TOOL)@($version)"
      let ver = (^mise which ver | str trim)
      let plan = (do { cd $release_dir; ^$ver status --format json } | from json)
      let targets = ($plan | get assets.matrix.include)
      if ($targets | is-empty) {
        error make --unspanned { msg: "✘ the release declares no asset targets" }
      }

      for target in ($targets | where {|t| $t.os != "linux" and $t.os != "darwin" }) {
        print $"::notice::($target.id) runs on ($target.os), and no runner runs it natively"
      }

      let platforms = ($targets | each {|t| mise-platform $t } | str join ",")
      let include = (
        $targets
        | where {|t| $t.os == "linux" or $t.os == "darwin" }
        | each {|t|
          let musl = ($t.triple | str ends-with "-musl")
          {
            id: $t.id,
            labels: $t.labels,
            arch: $t.arch,
            platform: (mise-platform $t),
            libc: (if $t.os == "darwin" { "none" } else if $musl { "musl" } else { "gnu" }),
          }
        }
      )
      let matrix = ({ include: $include } | to json --raw)
      let out = ($env.GITHUB_OUTPUT? | default "")
      if ($out | is-not-empty) {
        $"platforms=($platforms)\nmatrix=($matrix)\n" | save --append $out
      }
      print ($include | to json)
    }
    rm -rf $project
  } catch {|err|
    rm -rf $project
    error make --unspanned { msg: $err.msg }
  }
}
