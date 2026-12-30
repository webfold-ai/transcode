The scalar VP8 keyframe primitives in lossy/ and the VP8L reader in lossless/
are adapted from image-rs/image-webp 0.2.5, revision
a82237884975794e69cdeee16226ab0c7be20c6c, under the MIT option.
See LICENSE-MIT. https://github.com/image-rs/image-webp
The port removes external I/O helpers, unused colour formats, encoder modes and
benchmarks. It adds edge replication for odd-size 4:2:0 images, pre-allocation
checks and a cap on entropy groups. The RIFF reader, animation writer, alpha
handling and public interfaces are maintained here. The independent dev crate
remains useful for checking the container, but shares decoder ancestry.
