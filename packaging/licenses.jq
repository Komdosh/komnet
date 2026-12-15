# Review whole Cargo license expressions. A substring match on MIT would
# also accept "MIT AND Unreviewed". Keep old slash-separated forms explicit.
def reviewed:
  [
    "MIT", "Apache-2.0", "BSD-2-Clause", "BSD-3-Clause", "ISC", "Unicode-3.0",
    "Zlib", "Unlicense", "0BSD", "BSL-1.0", "CC0-1.0",
    "MIT OR Apache-2.0", "Apache-2.0 OR MIT", "MIT/Apache-2.0",
    "0BSD OR MIT OR Apache-2.0", "Apache-2.0 OR BSL-1.0",
    "Apache-2.0 WITH LLVM-exception OR Apache-2.0 OR MIT",
    "BSD-2-Clause OR Apache-2.0 OR MIT", "MIT OR Apache-2.0 OR LGPL-2.1-or-later",
    "MIT OR Zlib OR Apache-2.0", "Unlicense OR MIT", "Unlicense/MIT",
    "Zlib OR Apache-2.0 OR MIT", "(MIT OR Apache-2.0) AND Unicode-3.0"
  ];
[.packages[] | select(.source != null) | .license as $license |
  select($license == null or (reviewed | index($license)) == null) |
  "\(.name) \(.version) (\(.license))"] |
if length == 0 then true else error("Review unrecognized licenses " + join(", ")) end
