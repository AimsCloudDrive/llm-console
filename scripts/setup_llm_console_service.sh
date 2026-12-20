#!/bin/bash
# 创建 llm-console systemd 服务（网关 65500 + 管理面板 65502，请使用 sudo 运行）
set -e

APP_DIR="/opt/llm-console"
BIN_FILE="$APP_DIR/bin/llm-console"
CONFIG_FILE="$APP_DIR/config/llm-console.toml"
ENV_FILE="/etc/llm-console.env"
WEB_INDEX="$APP_DIR/web/index.html"
RUN_USER="aims"

if [ "$EUID" -ne 0 ]; then
    echo "请使用 sudo 运行: sudo $0"
    exit 1
fi

[ -x "$BIN_FILE" ] || { echo "可执行文件不存在或不可执行: $BIN_FILE"; exit 1; }
[ -f "$CONFIG_FILE" ] || { echo "配置文件不存在: $CONFIG_FILE"; exit 1; }
[ -f "$ENV_FILE" ] || { echo "环境文件不存在: $ENV_FILE"; exit 1; }
[ -f "$WEB_INDEX" ] || { echo "前端构建产物不存在: $WEB_INDEX"; exit 1; }
id "$RUN_USER" >/dev/null 2>&1 || { echo "运行用户不存在: $RUN_USER"; exit 1; }

# 校验关键配置项，避免服务启动后行为不符合预期
for expected in \
    'gateway_listen = "127.0.0.1:65500"' \
    'admin_listen = "0.0.0.0:65502"' \
    'upstream = "http://127.0.0.1:65501"' \
    'unit = "qwen-server"' \
    'client_id = "llm-console"'
do
    grep -qF -- "$expected" "$CONFIG_FILE" || {
        echo "配置文件缺失或不正确: $expected"
        exit 1
    }
done

# 创建 llm-console systemd 服务文件
cat > /etc/systemd/system/llm-console.service << 'SERVICE_EOF'
[Unit]
Description=llm-console gateway and admin panel
After=network.target
Wants=network-online.target

[Service]
Type=simple
User=aims
Group=aims
Environment=HOME=/home/aims
WorkingDirectory=/opt/llm-console
EnvironmentFile=/etc/llm-console.env
ExecStart=/opt/llm-console/bin/llm-console --config /opt/llm-console/config/llm-console.toml
Restart=on-failure
RestartSec=3

[Install]
WantedBy=multi-user.target
SERVICE_EOF

# 重载 systemd 配置
systemctl daemon-reload

echo "llm-console 服务已创建，可执行文件: $BIN_FILE"
echo "网关监听 127.0.0.1:65500，管理面板监听 0.0.0.0:65502（经 frp 60083 与公网 Caddy 暴露）。"
echo "启用开机自启: sudo systemctl enable llm-console"
echo "启动服务: sudo systemctl start llm-console"
echo "查看状态: sudo systemctl status llm-console"
