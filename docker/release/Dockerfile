# ubuntu:24.04 matches the build toolchain (gcc-14 on ubuntu-24.04
# runners): the packaged debs require glibc >= 2.38 and the GCC 14
# C++ runtime, which ubuntu:20.04 (glibc 2.31) cannot provide.
FROM ubuntu:24.04@sha256:168a88cc61bdd95c8f871e3903d4e0a525e340c2b28a70dadd6d1503ecc7c391

# Install iroha and iroha_shepherd
COPY iroha.deb /tmp/iroha.deb
COPY iroha_shepherd.deb /tmp/iroha_shepherd.deb
# apt does not retry failed fetches by default; enable retries for
# transient mirror failures (5xx/timeouts) seen in CI.
RUN echo 'Acquire::Retries "5"; Acquire::http::Timeout "30"; Acquire::https::Timeout "30";' \
        > /etc/apt/apt.conf.d/99iroha-retries && \
    set -e; for i in 1 2 3 4 5; do \
        apt-get update && break || { [ "$i" -eq 5 ] && exit 1; sleep $((i * 15)); }; \
    done; \
    apt-get install -y --no-install-recommends jq /tmp/iroha.deb /tmp/iroha_shepherd.deb; \
    rm -f /tmp/iroha.deb /tmp/iroha_shepherd.deb; \
    apt-get -y clean && \
    rm -rf /var/lib/apt/lists/*

WORKDIR /opt/iroha_data

COPY entrypoint.sh wait-for-it.sh healthcheck.sh /
RUN chmod +x /entrypoint.sh /wait-for-it.sh /healthcheck.sh

# /healthcheck is served by the built-in HTTP server (default port 50508,
# configurable via "healthcheck_port" in config.json). The probe script
# implements the readiness contract: HTTP 200 AND JSON "status":true.
HEALTHCHECK --interval=30s --timeout=5s --start-period=120s --retries=3 \
    CMD ["/healthcheck.sh"]

ENTRYPOINT ["/entrypoint.sh"]
CMD ["irohad"]
