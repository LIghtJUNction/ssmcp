# Set the connection in [background] in config.toml, then select Start service.
set -- ssmcp -F "$SSMCP_STATE/config.toml" --background
