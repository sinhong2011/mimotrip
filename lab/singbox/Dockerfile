FROM ghcr.io/sagernet/sing-box:v1.14.12@sha256:6b1addb0c697cf7b8eb6ae6ff10466bf75744dd09f486ec60eb48a5386ae9bbb AS server
FROM ghcr.io/xtls/xray-core:26.12.22@sha256:79bff179bca033e4ffd65b44ff194561330e1514ebf55a9da44aadd6a195afb7 AS client
FROM python:3.13-alpine@sha256:2dafa4c95926379dcc636436837cce19e084c7c42cf65f141e011529febca06e
COPY --from=server /usr/local/bin/sing-box /usr/local/bin/sing-box
COPY --from=client /usr/local/bin/xray /usr/local/bin/xray
COPY probe.py /probe.py
USER 65532:65532
ENTRYPOINT ["python3", "-I", "-B", "/probe.py", "--isolated"]
