#!/usr/bin/env bash
set -euo pipefail
if [[ $(uname -s) != Linux ]]; then echo '仅支持 Linux'; exit 1; fi
if [[ $# -ne 2 ]]; then echo '用法: sudo bash scripts/install-linux.sh /path/pqs-server /path/dist'; exit 1; fi
if [[ $EUID -ne 0 ]]; then echo '安装系统服务需要 root 权限'; exit 1; fi
source_binary=$(realpath "$1")
source_assets=$(realpath "$2")
[[ -x "$source_binary" && -f "$source_assets/index.html" ]] || { echo '服务程序或网页资源不存在'; exit 1; }
command -v systemctl >/dev/null || { echo '需要 systemd'; exit 1; }
source /etc/os-release
case "$ID" in
  ubuntu|debian)
    apt-get update
    apt-get install -y build-essential pkg-config libcurl4-openssl-dev libsqlite3-dev git perl ca-certificates curl tar xz-utils
    ;;
  centos|rocky|almalinux|rhel)
    pqs_pkg_manager=dnf
    command -v dnf >/dev/null || pqs_pkg_manager=yum
    "$pqs_pkg_manager" install -y gcc gcc-c++ make pkgconfig libcurl-devel sqlite-devel git perl-core ca-certificates curl tar gzip xz
    ;;
  *) echo "未验证的发行版：$ID"; exit 1;;
esac
if [[ -f /etc/systemd/system/php-quick-start.service ]]; then echo '服务已安装，请先备份并停止服务后按升级文档更新'; exit 1; fi
if ! id pqs >/dev/null 2>&1; then useradd --system --home-dir /var/lib/php-quick-start --shell /usr/sbin/nologin pqs; fi
install -d -m 0755 /opt/php-quick-start /opt/php-quick-start/dist
install -m 0755 "$source_binary" /opt/php-quick-start/pqs-server
cp -R "$source_assets/." /opt/php-quick-start/dist/
install -d -o pqs -g pqs -m 0700 /var/lib/php-quick-start
install -d -o pqs -g pqs -m 0750 /srv/php-quick-start
read -r -s -p '设置管理员密码（至少 12 位）: ' pqs_admin_password
echo
printf '%s' "$pqs_admin_password" | runuser -u pqs -- /opt/php-quick-start/pqs-server --data-dir /var/lib/php-quick-start --init-admin
unset pqs_admin_password
cat > /etc/systemd/system/php-quick-start.service <<'UNIT'
[Unit]
Description=PHP Quick Start management server
After=network-online.target
Wants=network-online.target
[Service]
Type=simple
User=pqs
Group=pqs
Environment=PQS_DATA_DIR=/var/lib/php-quick-start
Environment=PQS_PROJECT_ROOT=/srv/php-quick-start
ExecStart=/opt/php-quick-start/pqs-server --bind 127.0.0.1:7390 --static-dir /opt/php-quick-start/dist
WorkingDirectory=/var/lib/php-quick-start
Restart=on-failure
RestartSec=5
KillMode=control-group
TimeoutStopSec=30
NoNewPrivileges=true
PrivateTmp=true
ProtectSystem=strict
ProtectHome=true
ReadWritePaths=/var/lib/php-quick-start /srv/php-quick-start
AmbientCapabilities=CAP_NET_BIND_SERVICE
CapabilityBoundingSet=CAP_NET_BIND_SERVICE
UMask=0077
[Install]
WantedBy=multi-user.target
UNIT
systemctl daemon-reload
systemctl enable --now php-quick-start.service
echo '安装完成。管理端默认仅本机可访问：127.0.0.1:7390。通过 SSH 转发或独立 TLS 反向代理访问。项目目录：/srv/php-quick-start。未修改现有网站、数据库或防火墙。'
