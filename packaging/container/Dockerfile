# FunDB and the FoundationDB it needs. packaging/build.sh makes the directory that this uses.
FROM debian:13-slim
RUN useradd --uid 10001 --home-dir /var/lib/foundationdb --shell /usr/sbin/nologin fundb \
 && mkdir -p /var/lib/foundationdb /run/fundb && chown fundb:fundb /var/lib/foundationdb /run/fundb
COPY sbin/ /usr/sbin/
COPY bin/ /usr/bin/
COPY lib/ /usr/lib/
COPY doc/ /usr/share/doc/fundb/
COPY doc-foundationdb/ /usr/share/doc/fundb-foundationdb/
COPY entrypoint.sh /usr/bin/fundb-container
USER fundb
VOLUME /var/lib/foundationdb
EXPOSE 3306
ENTRYPOINT ["fundb-container"]
CMD ["single"]
HEALTHCHECK --interval=60s --start-period=60s --start-interval=2s --timeout=10s CMD ["fundb-container", "healthy"]
