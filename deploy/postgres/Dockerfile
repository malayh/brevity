FROM pgvector/pgvector:pg16

RUN apt-get update \
    && apt-get install -y --no-install-recommends pgbackrest ca-certificates \
    && rm -rf /var/lib/apt/lists/* \
    && mkdir -p /etc/pgbackrest /var/log/pgbackrest /var/spool/pgbackrest \
    && chown -R postgres:postgres /etc/pgbackrest /var/log/pgbackrest /var/spool/pgbackrest

COPY pgbackrest.conf /etc/pgbackrest/pgbackrest.conf
COPY start.sh /usr/local/bin/brevity-pg-start.sh
COPY init.sql /docker-entrypoint-initdb.d/init.sql
RUN chown postgres:postgres /etc/pgbackrest/pgbackrest.conf \
    && chmod 640 /etc/pgbackrest/pgbackrest.conf \
    && chmod 755 /usr/local/bin/brevity-pg-start.sh

ENTRYPOINT ["/usr/local/bin/brevity-pg-start.sh"]
CMD ["postgres", "-c", "wal_level=replica", "-c", "archive_mode=on", "-c", "archive_timeout=60", "-c", "max_wal_senders=3", "-c", "archive_command=pgbackrest --stanza=brevity archive-push %p"]
