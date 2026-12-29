FROM ghcr.io/sagernet/sing-box:v1.14.12@sha256:6b1addb0c697cf7b8eb6ae6ff10466bf75744dd09f486ec60eb48a5386ae9bbb AS sing
FROM metacubex/mihomo:v1.19.36@sha256:56cc59a16cd78486be9d02b48a3d43ce2581c49e3392f16022ce8b79a6599cfd AS meta
FROM python:3.13-alpine@sha256:2dafa4c95926379dcc636436837cce19e084c7c42cf65f141e011529febca06e
COPY --from=sing /usr/local/bin/sing-box /usr/local/bin/sing-box
COPY --from=meta /mihomo /usr/local/bin/mihomo
COPY probe.py plans.json /lab/
WORKDIR /tmp
ENTRYPOINT ["python3","-I","-B","/lab/probe.py"]
