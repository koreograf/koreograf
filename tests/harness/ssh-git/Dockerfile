# Throwaway SSH and git target for the image smoke.
FROM debian:bookworm-slim@sha256:e67eeead736ff7bbe258ef088bff683635c561b1fcfefad0806c1df4ab49ce0e

# hadolint ignore=DL3008 # Bookworm package names stay unpinned so security updates still apply.
RUN apt-get update \
    && apt-get install -y --no-install-recommends git openssh-server \
    && rm -rf /var/lib/apt/lists/*

COPY entrypoint.sh /usr/local/bin/ssh-git-entrypoint
RUN chmod 755 /usr/local/bin/ssh-git-entrypoint

EXPOSE 22
ENTRYPOINT ["/usr/local/bin/ssh-git-entrypoint"]
