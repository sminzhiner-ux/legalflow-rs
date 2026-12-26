FROM python:3.12-slim-bookworm@sha256:44cf1793efa7c7a476bb0f2cff81443f4a072c90c1cb127e2924933daa3e8c64
RUN apt-get update && DEBIAN_FRONTEND=noninteractive apt-get install -y --no-install-recommends dovecot-imapd openssl \
    && rm -rf /var/lib/apt/lists/* /etc/dovecot/private/* /etc/ssl/private/* \
    && groupadd --gid 65532 study && useradd --no-create-home --home-dir /data --uid 65532 --gid study study
COPY mail.conf /etc/dovecot/dovecot.conf
COPY trial.py /trial.py
COPY examples/ /control/
USER 65532:65532
ENV HOME=/data
ENTRYPOINT ["/usr/local/bin/python3", "-I", "-B", "/trial.py"]
CMD ["serve"]
