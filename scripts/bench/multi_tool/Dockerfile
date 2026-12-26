# Pinned Phase 19 multi-tool benchmark image (supports native linux/arm64 and linux/amd64 builds).
# JF 2.3.1 is compiled from its official release tarball (sha256 verified). Competitors come from
# explicit bioconda:: namespaces at exact pinned versions via micromamba 2.10.0-1 (sha256 verified).
FROM debian:bookworm-slim

ENV DEBIAN_FRONTEND=noninteractive \
    MAMBA_ROOT_PREFIX=/opt/micromamba \
    PATH=/opt/conda/bin:/usr/local/bin:$PATH \
    LD_LIBRARY_PATH=/opt/conda/lib

RUN apt-get update && apt-get install -y --no-install-recommends \
      ca-certificates curl bzip2 xz-utils gzip \
      build-essential pkg-config zlib1g-dev libbz2-dev liblzma-dev \
      python3 python3-pip time procps coreutils gawk \
    && rm -rf /var/lib/apt/lists/*

# Micromamba pinned by version + sha256 per architecture.
RUN set -eux; \
    arch="$(dpkg --print-architecture)"; \
    if [ "$arch" = "amd64" ]; then \
      url="https://github.com/mamba-org/micromamba-releases/releases/download/2.10.0-1/micromamba-linux-64"; \
      sha="73ffc9f5294c552c6abf3c647a014e3076a19e6dccd01286302e923a1cba9d1d"; \
    elif [ "$arch" = "arm64" ]; then \
      url="https://github.com/mamba-org/micromamba-releases/releases/download/2.10.0-1/micromamba-linux-aarch64"; \
      sha="5f052d6b83c48b49cadd4a1819600835e8d9d33052879a9b68c9880de90e4b07"; \
    else \
      echo "unsupported arch: $arch" >&2; exit 1; \
    fi; \
    curl -fsSL "$url" -o /usr/local/bin/micromamba; \
    echo "$sha  /usr/local/bin/micromamba" | sha256sum -c -; \
    chmod +x /usr/local/bin/micromamba

# Pinned Bioconda tools (explicit bioconda:: namespace; never install conda 'jellyfish').
RUN set -eux; \
    micromamba create -y -p /opt/conda --strict-channel-priority \
      -c conda-forge -c bioconda \
      "bioconda::kmc=3.2.4" \
      "bioconda::meryl=1.4.2" \
      "bioconda::dsk=2.3.3" \
      "bioconda::fastk=1.2" \
      "bioconda::ntcard=1.2.2" \
    && micromamba clean -afy \
    && micromamba list -p /opt/conda --explicit > /usr/local/share/conda-explicit.lock

# Jellyfish 2.3.1 from official release tarball with pinned SHA-256.
RUN set -eux; \
    curl -fsSL "https://github.com/gmarcais/Jellyfish/releases/download/v2.3.1/jellyfish-2.3.1.tar.gz" -o /tmp/jf.tar.gz; \
    echo "ee032b57257948ca0f0610883099267572c91a635eecbd88ae5d8974c2430fcd  /tmp/jf.tar.gz" | sha256sum -c -; \
    tar -xzf /tmp/jf.tar.gz -C /tmp; \
    cd /tmp/jellyfish-2.3.1; \
    CXXFLAGS="-O3 -DNDEBUG -std=c++11" ./configure --prefix=/usr/local --disable-htslib; \
    make -j"$(nproc)"; \
    make install; \
    ldconfig; \
    cd /; rm -rf /tmp/jf.tar.gz /tmp/jellyfish-2.3.1

COPY config.json /opt/multi_tool/config.json
COPY verify_install.py /opt/multi_tool/verify_install.py

# Build-time empirical gate: verifies exact versions, canonical defaults, -ci1 singleton retention,
# -cs1000000 non-truncation, JF --timing Counting segment and -g gzip generator, meryl print format.
RUN python3 /opt/multi_tool/verify_install.py --config /opt/multi_tool/config.json --out /usr/local/share/multi_tool_verified.json
