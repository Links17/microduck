FROM python:3.12-slim
RUN apt-get update && apt-get install -y --no-install-recommends openssh-client sshpass && rm -rf /var/lib/apt/lists/*
WORKDIR /srv/gpu
COPY requirements.txt .
RUN pip install --no-cache-dir -r requirements.txt
COPY demonstrations.py imitation.py api.py plans.py service.py worker.py runner.py ./
ENV PORT=7823 DATA_DIR=/data
EXPOSE 7823
CMD ["uvicorn","api:app","--host","0.0.0.0","--port","7823"]
