FROM ubuntu:20.04@sha256:8feb4d8ca5354def3d8fce243717141ce31e2c428701f6682bd2fafe15388214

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
    apt-get install -y /tmp/iroha.deb /tmp/iroha_shepherd.deb; \
    rm -f /tmp/iroha.deb /tmp/iroha_shepherd.deb; \
    apt-get -y clean && \
    rm -rf /var/lib/apt/lists/*

WORKDIR /opt/iroha_data

COPY entrypoint.sh wait-for-it.sh /
RUN chmod +x /entrypoint.sh /wait-for-it.sh
ENTRYPOINT ["/entrypoint.sh"]
CMD ["irohad"]
