FROM node:22-alpine AS builder
WORKDIR /app
COPY package.json package-lock.json* ./
RUN npm ci || npm install
COPY . .
RUN npm run build

FROM node:22-alpine
WORKDIR /app
ENV NODE_ENV=production
ENV PORT=6623
COPY --from=builder /app/dist ./dist
COPY server.mjs ./server.mjs
USER node
EXPOSE 6623
CMD ["node", "server.mjs"]
