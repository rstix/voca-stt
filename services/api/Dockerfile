# The Voca server as a container image, for hosting it for friends (see docs/server.md).
#
#   docker build -t voca-api services/api
#   docker run -p 8787:8787 -e DEEPGRAM_API_KEY=… -e VOCA_TOKENS=… voca-api
#
# Configuration comes only from environment variables (the host's secret settings). No .env file
# is copied in, and the image holds no secrets.

FROM python:3.13-slim AS build
# uv from PyPI (pinned), to install exactly the versions in uv.lock.
RUN pip install --no-cache-dir uv==0.11.32
WORKDIR /app
ENV UV_COMPILE_BYTECODE=1 UV_LINK_MODE=copy UV_PYTHON_DOWNLOADS=never
# Dependencies first, so code changes don't reinstall them.
COPY pyproject.toml uv.lock ./
RUN uv sync --frozen --no-dev --no-install-project
COPY app ./app
RUN uv sync --frozen --no-dev --no-editable

FROM python:3.13-slim
RUN useradd --create-home --uid 10001 voca
COPY --from=build /app/.venv /app/.venv
ENV PATH="/app/.venv/bin:$PATH" \
    PYTHONUNBUFFERED=1 \
    VOCA_HOST=0.0.0.0
USER voca
EXPOSE 8787
CMD ["voca-api"]
