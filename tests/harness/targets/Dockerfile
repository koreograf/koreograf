# SSH target for the lab. BASE is a Debian, Ubuntu, Rocky, or Alma image.
ARG BASE=debian:bookworm-slim@sha256:e67eeead736ff7bbe258ef088bff683635c561b1fcfefad0806c1df4ab49ce0e
FROM ${BASE}

COPY install.sh entrypoint.sh /tmp/harness/
RUN chmod 755 /tmp/harness/install.sh /tmp/harness/entrypoint.sh \
    && /tmp/harness/install.sh \
    && mv /tmp/harness/entrypoint.sh /usr/local/bin/harness-sshd \
    && rm -rf /tmp/harness

EXPOSE 22
ENTRYPOINT ["/usr/local/bin/harness-sshd"]
